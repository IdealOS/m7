//! wgpu renderer for a [`DrawList`]: instanced SDF quads, textured images, and
//! glyphon text, in that order within each layer.
//!
//! The renderer knows nothing about windows or backends. It records into a
//! command encoder targeting any texture view, so the hosted window, the KMS
//! backend and headless screenshots all share it.

use crate::gpu_work;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

use bytemuck::{Pod, Zeroable};
use glyphon::{
    Cache, Color, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use protocol::NodeId;

use crate::alias::{self, PxRect};
use crate::backdrop;
use crate::occlusion::{self, Cover, Px};
use crate::paragraphs::Paragraphs;
use crate::transform::Affine;
use wgpu::util::DeviceExt;

use crate::scene::{
    BorderGradient, BorderMode, Dash, DrawList, Geometry, Gradient, ImageItem, MAX_STOPS, QuadItem, Rect,
    Rgba, TextFill, TextItem, premultiplied,
};

/// The glyph atlas's side in pixels from the start (see [`Renderer::grow_atlas`]):
/// 4 MB, where a desktop's glyphs fit with room for an email's.
const ATLAS_SIZE: u32 = 2048;

/// What `particles.wgsl` needs besides the globals.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ParticleUniform {
    time: f32,
    scale: f32,
    _pad: [f32; 2],
    /// The flakes' colour, linear: white, but for the screen's tint.
    color: [f32; 4],
}

/// Snow is culled ([`Renderer::place_particles`]) when drawn in this many
/// rectangles or more. On the Pi at 3440x1440, drawing all of its 1,300 or so
/// flakes in one more rectangle costs the GPU about 0.2 ms, and uploading which to
/// draw costs about 0.25 ms (any upload does): culling paid in a frame drawn
/// straight on (7 to 11 pieces of desktop around windows, often more), not in a
/// buffered one (one or two rectangles), where it cost 0.3 ms.
const CULL_FROM: usize = 3;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 2],
    /// Where the render target's corner is on the frame (physical pixels): 0, 0 but
    /// for an alias ([`crate::alias`]). Shaders that work from a pixel's position
    /// add it, so a pixel shades as it would drawn on the whole frame.
    origin: [f32; 2],
    /// A transformed group's layer: the map from where its items are to the frame
    /// (physical pixels), its 2x2 part by columns then its translation.
    xform: [f32; 4],
    xlate: [f32; 2],
    /// How much it scales lengths: the square root of its determinant, 1 without.
    aa: f32,
    /// 1 with a transform, 0 without.
    transformed: f32,
    /// The map back.
    inverse: [f32; 4],
    inverse_t: [f32; 2],
    _pad: [f32; 2],
}

impl Globals {
    fn new(viewport: [f32; 2], origin: [f32; 2], xf: Option<&Affine>) -> Globals {
        let m = xf.copied().unwrap_or(Affine::IDENTITY);
        let inv = m.inverse().unwrap_or(Affine::IDENTITY);
        Globals {
            viewport,
            origin,
            xform: [m.a, m.b, m.c, m.d],
            xlate: [m.e, m.f],
            aa: (m.a * m.d - m.b * m.c).abs().sqrt().max(1e-3),
            transformed: if xf.is_some() { 1.0 } else { 0.0 },
            inverse: [inv.a, inv.b, inv.c, inv.d],
            inverse_t: [inv.e, inv.f],
            _pad: [0.0; 2],
        }
    }
}

/// A transform's bits, to key the globals made for it.
fn xf_key(m: &Affine) -> [u32; 6] {
    [m.a, m.b, m.c, m.d, m.e, m.f].map(f32::to_bits)
}

/// A quad of a single colour, for the plain pipeline: nearly every quad.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct QuadInstance {
    rect: [f32; 4],
    /// Linear RGBA.
    color: [f32; 4],
    border_color: [f32; 4],
    /// Radius, border width and blur (physical px), and nothing. An inset
    /// shadow's border width is [`INSET`], and its `border_color` holds where
    /// its clear middle is: offset x and y and spread (physical px), and 0.
    params: [f32; 4],
    clip: [f32; 4],
}

/// The border width that marks an inset shadow (quad.wgsl's `shade`).
const INSET: f32 = -1.0;

impl QuadInstance {
    fn of(q: &QuadItem, scale: f32) -> QuadInstance {
        let mut quad = QuadInstance {
            rect: phys(q.rect, scale),
            color: q.color.to_linear(),
            border_color: q.border_color.to_linear(),
            params: [packed_radius(q, scale), q.border_width * scale, q.blur.max(0.0) * scale, 0.0],
            clip: phys(q.clip, scale),
        };
        if let Some(i) = q.inset {
            quad.params[1] = INSET;
            quad.border_color = [i.dx * scale, i.dy * scale, i.spread * scale, 0.0];
        }
        quad
    }
}

/// The part of a plain quad (physical px, untransformed) whose every pixel is its
/// fill: inside its corners, its border and the pixel of anti-aliasing at its edge,
/// as quad.wgsl's `shade` finds before it returns the fill, with a pixel more to
/// spare, in whole pixels. `None` for a shadow, or a quad too small to have one
/// worth drawing apart.
fn solid_part(q: &QuadInstance) -> Option<[f32; 4]> {
    let [radius, border, blur, _] = q.params;
    if blur > 0.0 || border == INSET {
        return None;
    }
    // The packed radius holds the square corners' bits: take the radius alone,
    // as if every corner were round.
    let radius = radius % CORNER_UNIT;
    let inset = radius.max(border) + 1.0;
    let [x, y, w, h] = q.rect;
    let (l, t) = ((x + inset).ceil() + 1.0, (y + inset).ceil() + 1.0);
    let (r, b) = ((x + w - inset).floor() - 1.0, (y + h - inset).floor() - 1.0);
    (r - l >= SOLID_MIN && b - t >= SOLID_MIN).then_some([l, t, r - l, b - t])
}

/// The part of a dashed border's box (as [`solid_part`]'s of a plain quad)
/// inside its border, its corners and a pixel of anti-aliasing, where
/// fs_dashed gives the fill: drawn apart as a plain quad's, so that fs_dashed
/// shades only the border round it. `None` for any other quad, a bar (no
/// border of its own) or one with too little inside.
fn dashed_solid(q: &GradientInstance) -> Option<[f32; 4]> {
    if !matches!(gradient_pipe(q), Pipe::Dashed | Pipe::DashedRound) || q.params[1] <= 0.0 {
        return None;
    }
    let most = q.corners.iter().flatten().fold(0.0f32, |m, &r| m.max(r));
    let inset = most.max(q.params[1]) + 1.0;
    let [x, y, w, h] = q.rect;
    let (l, t) = ((x + inset).ceil() + 1.0, (y + inset).ceil() + 1.0);
    let (r, b) = ((x + w - inset).floor() - 1.0, (y + h - inset).floor() - 1.0);
    (r - l >= SOLID_MIN && b - t >= SOLID_MIN).then_some([l, t, r - l, b - t])
}

/// A solid part narrower or shorter than this (physical px) isn't drawn apart: it
/// saves less than the extra pieces round it cost.
const SOLID_MIN: f32 = 8.0;

/// `piece` (x, y, w, h) as the part of it in `solid` (marked true) and up to four
/// bands round that (false); or whole and false if it misses `solid`.
fn split_solid(piece: [f32; 4], solid: Option<[f32; 4]>) -> Vec<([f32; 4], bool)> {
    let [px, py, pw, ph] = piece;
    let Some([sx, sy, sw, sh]) = solid else { return vec![(piece, false)] };
    let (l, t) = (px.max(sx), py.max(sy));
    let (r, b) = ((px + pw).min(sx + sw), (py + ph).min(sy + sh));
    if r - l < SOLID_MIN || b - t < SOLID_MIN {
        return vec![(piece, false)];
    }
    let mut parts = vec![([l, t, r - l, b - t], true)];
    let mut band = |x: f32, y: f32, w: f32, h: f32| {
        if w > 0.0 && h > 0.0 {
            parts.push(([x, y, w, h], false));
        }
    };
    band(px, py, pw, t - py); // above
    band(px, b, pw, py + ph - b); // below
    band(px, t, l - px, b - t); // left
    band(r, t, px + pw - r, b - t); // right
    parts
}

/// What quad.wgsl's `corner_radius` reads: a quad's radius in physical px (at
/// most just under [`CORNER_UNIT`]), plus [`CORNER_UNIT`] for each of its square
/// corners' bits.
fn packed_radius(q: &QuadItem, scale: f32) -> f32 {
    let r = (q.radius * scale).clamp(0.0, CORNER_UNIT - 1.0);
    r + f32::from(q.square & QuadItem::SQUARE_ALL) * CORNER_UNIT
}

/// quad.wgsl's `CORNER_UNIT`.
const CORNER_UNIT: f32 = 8192.0;

/// What gradients share: the quad shader's, and text's paints (`paint.wgsl`,
/// for the curves and glyphon shaders).
pub(crate) const PAINT_WGSL: &str = concat!(include_str!("gradient.wgsl"), include_str!("paint.wgsl"));
/// The quad and backdrop shaders, each after the noise they share (`noise.wgsl`):
/// the dither's pattern and grain.
const QUAD_WGSL: &str =
    concat!(include_str!("noise.wgsl"), include_str!("gradient.wgsl"), include_str!("quad.wgsl"));
const BACKDROP_WGSL: &str = concat!(include_str!("noise.wgsl"), include_str!("backdrop.wgsl"));

/// What a gradient is, in `GradientInstance::params`'s last slot. A repeating
/// one is its kind plus [`KIND_REPEATING`] (see `shape_of` in quad.wgsl), which
/// keeps the vertex shader's attributes to five. Linear and radial ones, and
/// repeating ones, are numbered as before conic gradients, so the shader most
/// gradients take (fs_main) is the same few instructions; conic ones, and
/// [`KIND_MANY`], only the full shaders take ([`full_kind`]).
const KIND_NONE: f32 = 0.0;
const KIND_LINEAR: f32 = 1.0;
const KIND_RADIAL: f32 = 2.0;
const KIND_CONIC: f32 = 5.0;
const KIND_REPEATING: f32 = 2.0;
/// Added to a gradient's kind when it has more than eight stops, so it takes
/// the full shaders ([`full_kind`]), which read all sixteen; the others read
/// only the first eight (see `few_segment` in quad.wgsl).
const KIND_MANY: f32 = 16.0;

/// A kind's shape, without its repeating or its many stops: [`KIND_LINEAR`],
/// [`KIND_RADIAL`] or [`KIND_CONIC`].
fn shape_of(kind: f32) -> f32 {
    let kind = if kind > KIND_MANY - 0.5 { kind - KIND_MANY } else { kind };
    if kind > KIND_CONIC - 0.5 {
        KIND_CONIC
    } else if kind > KIND_REPEATING + 0.5 {
        kind - KIND_REPEATING
    } else {
        kind
    }
}

/// A quad for the gradient pipeline: a gradient's, or any quad's while plain
/// quads are off. The vertex shader reads its first five fields as attributes;
/// the fragment shader reads the rest from the instance buffer.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GradientInstance {
    rect: [f32; 4],
    border_color: [f32; 4],
    /// Radius, border width and blur (physical px), and the kind of gradient:
    /// [`KIND_NONE`] is `colors[0]` alone.
    params: [f32; 4],
    clip: [f32; 4],
    /// For [`KIND_LINEAR`], its direction (a unit vector) and length (physical
    /// px), and nothing; for [`KIND_RADIAL`], its centre from the rect's top left
    /// and its radii (physical px); for [`KIND_CONIC`], its centre and where its
    /// turn starts (radians clockwise from straight up), and nothing.
    line: [f32; 4],
    /// Its colours, premultiplied sRGB, which is what CSS blends them in. Past its
    /// last, the last again.
    colors: [[f32; 4]; MAX_STOPS],
    /// Where along it each colour is: 0 at its start, 1 at its end, maybe past.
    stops: [f32; MAX_STOPS],
    /// How much grain goes over its fill, 0 to 1 ([`Gradient::grain`]); 1
    /// when its corners are `corners` ([`EXACT_CORNERS`]); then nothing.
    effects: [f32; 4],
    /// Each corner's radii across and down (physical px), top left, top
    /// right, bottom right, bottom left: for corners its radius and square
    /// ones can't say ([`QuadItem::corners`]). Only `fs_full` reads them.
    corners: [[f32; 4]; 2],
}

/// In [`GradientInstance::effects`]' second slot: the quad's corners are its
/// `corners`, which only the full shader draws (see `shade_exact` in
/// quad.wgsl), so fs_plain and fs_main stay as they were. One more for a
/// border in dashes, two more for one in dots ([`QuadItem::dash`]), which
/// `shade_exact` draws too.
const EXACT_CORNERS: f32 = 1.0;

/// Whether quad `q` is drawn by `shade_exact`: corners of their own, or a
/// border in dashes or dots (not a shadow's: shadows have no border).
fn exact(q: &QuadItem) -> bool {
    q.inset.is_none() && (q.corners.is_some() || (q.dash != Dash::Solid && !q.is_shadow()))
}

impl GradientInstance {
    fn of(q: &QuadItem, scale: f32) -> GradientInstance {
        let QuadInstance { rect, color: _, border_color, params, clip } = QuadInstance::of(q, scale);
        let mut quad = GradientInstance {
            rect,
            border_color,
            params,
            clip,
            line: [0.0; 4],
            colors: [premultiplied(q.color); MAX_STOPS],
            stops: [0.0; MAX_STOPS],
            effects: [0.0; 4],
            corners: [[0.0; 4]; 2],
        };
        quad.params[3] = KIND_NONE;
        // An inset shadow keeps its one radius: shade_exact draws no inset.
        if exact(q) {
            // Corners its radius and square ones say, if it has none of its own.
            let c = q.corners.map(|c| c.get()).unwrap_or_else(|| {
                std::array::from_fn(|i| if q.square & (1 << i) != 0 { [0.0; 2] } else { [q.radius; 2] })
            });
            let c = c.map(|r| r.map(|v| v * scale));
            quad.corners = [[c[0][0], c[0][1], c[1][0], c[1][1]], [c[2][0], c[2][1], c[3][0], c[3][1]]];
            quad.effects[1] = EXACT_CORNERS
                + match q.dash {
                    Dash::Solid => 0.0,
                    Dash::Dashed => 1.0,
                    Dash::Dotted => 2.0,
                };
        }
        if let Some(g) = &q.gradient {
            let (kind, line, colors, stops) = ramp(g, q.rect, scale);
            (quad.params[3], quad.line, quad.stops) = (kind, line, stops);
            quad.colors = colors.map(premultiplied);
            quad.effects[0] = g.grain;
        }
        quad
    }
}

/// Gradient `g` laid out across `rect`, at `scale`: its kind, what goes in an
/// instance's `line` slot, its colours and where along it each one is. Past its
/// last colour, the last again.
fn ramp(g: &Gradient, rect: Rect, scale: f32) -> (f32, [f32; 4], [Rgba; MAX_STOPS], [f32; MAX_STOPS]) {
    // Laid out in logical px, which explicit radii are given in.
    let geometry = g.geometry(rect.w, rect.h);
    let stops = g.stops(geometry.len());
    let stop = |i: usize| stops[i.min(stops.len() - 1)];
    let (kind, line) = match geometry {
        Geometry::Line { dir: [x, y], len } => (KIND_LINEAR, [x, y, len * scale, 0.0]),
        Geometry::Ellipse { center: [cx, cy], radii: [rx, ry] } => {
            (KIND_RADIAL, [cx * scale, cy * scale, rx * scale, ry * scale])
        }
        Geometry::Conic { center: [cx, cy], from } => {
            (KIND_CONIC, [cx * scale, cy * scale, from.to_radians(), 0.0])
        }
    };
    let kind = if g.repeating { kind + KIND_REPEATING } else { kind };
    let kind = if stops.len() > 8 { kind + KIND_MANY } else { kind };
    (kind, line, std::array::from_fn(|i| stop(i).color), std::array::from_fn(|i| stop(i).at))
}

/// Gradient text's paint, as paint.wgsl's `Paint` reads it from the paints
/// buffer: its gradient laid out across its box, physical px.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PaintInstance {
    rect: [f32; 4],
    line: [f32; 4],
    /// Its kind, then nothing.
    kind: [f32; 4],
    /// Premultiplied sRGB.
    colors: [[f32; 4]; MAX_STOPS],
    stops: [f32; MAX_STOPS],
}

impl PaintInstance {
    fn of(fill: &TextFill, scale: f32) -> PaintInstance {
        let (kind, line, colors, stops) = ramp(&fill.gradient, fill.rect, scale);
        PaintInstance {
            rect: phys(fill.rect, scale),
            line,
            kind: [kind, 0.0, 0.0, 0.0],
            colors: colors.map(premultiplied),
            stops,
        }
    }

    /// Path `p`'s gradient `g`, laid out across its geometry's bounds in path
    /// units, then placed as the path is.
    fn of_path(g: &Gradient, p: &crate::scene::PathItem, scale: f32) -> PaintInstance {
        let b = p.geometry.bounds;
        let k = p.scale * scale;
        let (kind, line, colors, stops) = ramp(g, b, k);
        PaintInstance {
            rect: [p.origin.0 * scale + b.x * k, p.origin.1 * scale + b.y * k, b.w * k, b.h * k],
            line,
            kind: [kind, 0.0, 0.0, 0.0],
            colors: colors.map(premultiplied),
            stops,
        }
    }

    /// The same for paints that look alike to an outline at `origin` (physical px),
    /// wherever that is.
    fn look(&self, origin: [f32; 4]) -> u64 {
        let near = |v: f32| (v * 64.0).round() as i64;
        let [x, y, w, h] = self.rect;
        let rect = [x - origin[0], y - origin[1], w, h].map(near);
        crate::stills::hash(&(rect, bytemuck::bytes_of(&PaintInstance { rect: [0.0; 4], ..*self })))
    }
}

/// The paints gradient text is drawn with (paint.wgsl), in a storage buffer
/// both text renderers read at group 2: the curves renderer through `curves`,
/// glyphon through the bind group its viewport holds.
struct Paints {
    buffer: wgpu::Buffer,
    capacity: usize,
    layout: wgpu::BindGroupLayout,
    curves: wgpu::BindGroup,
    /// glyphon's cache, for its own bind group of the buffer.
    text: Cache,
}

impl Paints {
    fn new(device: &wgpu::Device, text: Cache, viewport: &mut Viewport) -> Paints {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("paints"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let (buffer, curves) = Self::buffer(device, &layout, &text, viewport, 4);
        Paints { buffer, capacity: 4, layout, curves, text }
    }

    fn buffer(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        text: &Cache,
        viewport: &mut Viewport,
        capacity: usize,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("paints"),
                size: (capacity * std::mem::size_of::<PaintInstance>()) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );
        let curves = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("paints"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        viewport.set_paint(text.create_paint_bind_group(device, &buffer));
        (buffer, curves)
    }

    /// `paints` into the buffer, grown to hold them.
    fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: &mut Viewport,
        paints: &[PaintInstance],
    ) {
        if paints.len() > self.capacity {
            self.capacity = paints.len().next_power_of_two();
            (self.buffer, self.curves) =
                Self::buffer(device, &self.layout, &self.text, viewport, self.capacity);
        }
        if !paints.is_empty() {
            gpu_work::write_buffer(queue, &self.buffer, 0, bytemuck::cast_slice(paints));
        }
    }
}

/// How a [`BorderInstance`] fills its border, in its `mode` slot.
const MODE_LAYERED: f32 = 0.0;
const MODE_IMAGE: f32 = 1.0;
const MODE_TILED: f32 = 2.0;

/// A quad with a gradient border, for the border pipeline: its fill (one colour
/// or a gradient) and its border's gradient, drawn in one pass so the two meet
/// without a seam. The vertex shader reads its first three fields as attributes;
/// the fragment shader reads the rest from the instance buffer. The colours are
/// sRGB bytes, as they were given, four to a u32.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BorderInstance {
    rect: [f32; 4],
    /// Radius and border width (physical px), the fill's kind of gradient and the
    /// border's.
    params: [f32; 4],
    clip: [f32; 4],
    /// The fill's gradient as [`GradientInstance::line`], its colours (sRGB bytes,
    /// red lowest, not premultiplied) and where they are.
    line: [f32; 4],
    colors: [u32; MAX_STOPS],
    stops: [f32; MAX_STOPS],
    /// The border's likewise, laid out across the whole rect.
    border_line: [f32; 4],
    border_colors: [u32; MAX_STOPS],
    border_stops: [f32; MAX_STOPS],
    /// [`MODE_LAYERED`], [`MODE_IMAGE`] or [`MODE_TILED`]; for an image, how far in from the left
    /// and right edges it's sliced, and from the top and bottom (physical px); and
    /// how much grain goes over the fill, 0 to 1 ([`Gradient::grain`]).
    mode: [f32; 4],
}

impl BorderInstance {
    /// `q`'s, which has a border gradient.
    fn of(q: &QuadItem, border: &BorderGradient, scale: f32) -> BorderInstance {
        let pack = |c: Rgba| u32::from_le_bytes(c.0);
        let mut quad = BorderInstance {
            rect: phys(q.rect, scale),
            params: [packed_radius(q, scale), q.border_width * scale, KIND_NONE, KIND_NONE],
            clip: phys(q.clip, scale),
            line: [0.0; 4],
            colors: [pack(q.color); MAX_STOPS],
            stops: [0.0; MAX_STOPS],
            border_line: [0.0; 4],
            border_colors: [0; MAX_STOPS],
            border_stops: [0.0; MAX_STOPS],
            mode: [MODE_LAYERED, 0.0, 0.0, 0.0],
        };
        if let Some(g) = &q.gradient {
            // Layered, only the inside of the border shows the fill, and its
            // gradient is laid out across that. The shader still measures from the
            // rect: a line from its middle, which is the same, rings from its corner.
            let w = q.border_width;
            let inside = match border.mode {
                BorderMode::Layered => {
                    Rect { x: q.rect.x + w, y: q.rect.y + w, w: q.rect.w - 2.0 * w, h: q.rect.h - 2.0 * w }
                }
                BorderMode::Image { .. } => q.rect,
            };
            let inside = Rect { w: inside.w.max(0.0), h: inside.h.max(0.0), ..inside };
            let (kind, mut line, colors, stops) = ramp(g, inside, scale);
            // Rings and turns are placed from the rect's corner.
            if shape_of(kind) == KIND_RADIAL || shape_of(kind) == KIND_CONIC {
                line[0] += (inside.x - q.rect.x) * scale;
                line[1] += (inside.y - q.rect.y) * scale;
            }
            (quad.params[2], quad.line, quad.colors, quad.stops) = (kind, line, colors.map(pack), stops);
            quad.mode[3] = g.grain;
        }
        let (kind, line, colors, stops) = ramp(&border.gradient, q.rect, scale);
        (quad.params[3], quad.border_line, quad.border_colors, quad.border_stops) =
            (kind, line, colors.map(pack), stops);
        if let BorderMode::Image { slice } = border.mode {
            // At most all of the rect, as CSS has it.
            let across = slice.of(q.rect.w).clamp(0.0, q.rect.w.max(0.0));
            let down = slice.of(q.rect.h).clamp(0.0, q.rect.h.max(0.0));
            quad.mode = [MODE_IMAGE, across * scale, down * scale, quad.mode[3]];
        }
        quad
    }
}

impl BorderInstance {
    /// `q`'s, which has gradient `g` and a solid border, as CSS draws a background
    /// image: laid out across the padding box (inside the border) and repeated out
    /// under the border, which lies over it. The border's gradient is `g` with the
    /// border's colour composited over each stop, which is exact, and the shader
    /// tiles both from the padding box.
    fn tiled(q: &QuadItem, g: &Gradient, scale: f32) -> BorderInstance {
        let pack = |c: Rgba| u32::from_le_bytes(c.0);
        let w = q.border_width;
        let inside =
            Rect { x: 0.0, y: 0.0, w: (q.rect.w - 2.0 * w).max(0.0), h: (q.rect.h - 2.0 * w).max(0.0) };
        let (kind, line, colors, stops) = ramp(g, inside, scale);
        let (_, border_line, border_colors, border_stops) =
            ramp(&g.clone().under(q.border_color), inside, scale);
        BorderInstance {
            rect: phys(q.rect, scale),
            params: [packed_radius(q, scale), w * scale, kind, kind],
            clip: phys(q.clip, scale),
            line,
            colors: colors.map(pack),
            stops,
            border_line,
            border_colors: border_colors.map(pack),
            border_stops,
            mode: [MODE_TILED, 0.0, 0.0, g.grain],
        }
    }
}

/// What a backdrop mesh is made from: its rect (physical pixels), the display
/// scale, its colour and its gradient.
type BackdropKey = ([f32; 4], f32, Rgba, Option<crate::scene::Gradient>, Option<crate::night::Matrix>);

/// A still gradient backdrop drawn whole, once, into a texture the frame's size,
/// which every frame after copies from: one texel load a pixel, in place of the
/// mesh's triangles and the dither and grain hashes. On a Pi 4 at 3440x1440 the
/// mesh, a radial gradient with grain, took ~6.5 ms of a drag frame's GPU time.
///
/// Filled the second frame a backdrop stays the same, so one that animates (each
/// frame a new one) never is; emptied when it changes. A frame's worth of memory
/// (~20 MB at 3440x1440) only while there's a gradient.
#[derive(Default)]
struct BackdropCache {
    /// For a frame of this size, its texture, and the bind group that reads it.
    texture: Option<((u32, u32), wgpu::Texture, wgpu::BindGroup)>,
}

impl BackdropCache {
    fn ready_for(&self, size: (u32, u32)) -> bool {
        self.texture.as_ref().is_some_and(|(s, _, _)| *s == size)
    }
}

/// Which quad pipeline, and so which instance buffer, a run of quads draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pipe {
    Plain,
    Gradient,
    /// The gradient pipeline's other shader, for conic gradients and ones of
    /// more than eight stops ([`full_kind`]); the same instances.
    GradientFull,
    /// The gradient pipeline's shader for quads with corners of their own
    /// and no gradient (`fs_exact`): the same instances.
    Exact,
    /// Its shader for borders in dashes or dots, and bars, with no gradient
    /// and square corners (`fs_dashed`): the same instances. Apart from
    /// fs_exact, which their code would leave with half its threads on the
    /// Pi's GPU.
    Dashed,
    /// The same with a round corner (`fs_dashed_round`), whose code would do
    /// the same to fs_dashed.
    DashedRound,
    Border,
    /// The border pipeline's shader for image borders (`border-image`), which
    /// `fs_border` leaves out to keep to four threads on the Pi; the same
    /// instances.
    BorderImage,
    BorderFull,
}

/// Which pipeline draws gradient instance `quad`: corners of its own or a
/// dashed border, with a gradient, take the full shader; with no gradient,
/// fs_exact, fs_dashed or (a round corner) fs_dashed_round, which are apart so
/// that each keeps its threads on the Pi's GPU. A gradient that needs the full
/// shader ([`full_kind`]) or an inset shadow (a gradient pipeline's only while
/// plain quads are off) takes fs_full too; the rest, fs_main. fs_main has no
/// inset shadows' code, which cost every gradient's pixels on the Pi's GPU.
/// Grain stays in fs_main: in fs_full, which the Pi runs on half the threads,
/// a big grained gradient took 5 ms more a frame.
fn gradient_pipe(quad: &GradientInstance) -> Pipe {
    let exact = quad.effects[1] >= EXACT_CORNERS;
    if exact && quad.params[3] == KIND_NONE {
        if quad.effects[1] < EXACT_CORNERS + 0.5 {
            Pipe::Exact
        } else if quad.corners.iter().flatten().any(|&r| r > 0.0) {
            Pipe::DashedRound
        } else {
            Pipe::Dashed
        }
    } else if exact || full_kind(quad.params[3]) || quad.params[1] == INSET {
        Pipe::GradientFull
    } else {
        Pipe::Gradient
    }
}

/// Whether a gradient of `kind` takes the full shaders (`fs_full` and
/// `fs_border_full` in quad.wgsl): a conic one, or one of more than eight stops.
/// The rest take shaders without that code, which on the Pi's GPU costs a big
/// gradient's pixels even where they don't run it.
fn full_kind(kind: f32) -> bool {
    kind > KIND_MANY - 0.5 || shape_of(kind) == KIND_CONIC
}

/// A vertex buffer of instances, grown (to the next power of two) when a frame
/// has more than it holds.
struct Instances {
    label: &'static str,
    buffer: wgpu::Buffer,
    /// In bytes.
    capacity: u64,
    /// For a pipeline whose fragment shader reads its instances from the buffer,
    /// rather than having them passed from the vertex shader: the layout its bind
    /// group takes, and the bind group, made again whenever the buffer is.
    storage: Option<(wgpu::BindGroupLayout, wgpu::BindGroup)>,
}

impl Instances {
    fn new(device: &wgpu::Device, label: &'static str, capacity: u64) -> Instances {
        Instances { label, buffer: Self::buffer(device, label, capacity, false), capacity, storage: None }
    }

    /// Instances that the fragment shader also reads, through a bind group of
    /// `layout` (group 1).
    fn readable(
        device: &wgpu::Device,
        label: &'static str,
        capacity: u64,
        layout: &wgpu::BindGroupLayout,
    ) -> Instances {
        let buffer = Self::buffer(device, label, capacity, true);
        let group = Self::bind_group(device, label, layout, &buffer);
        Instances { label, buffer, capacity, storage: Some((layout.clone(), group)) }
    }

    fn buffer(device: &wgpu::Device, label: &'static str, size: u64, storage: bool) -> wgpu::Buffer {
        let mut usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;
        if storage {
            usage |= wgpu::BufferUsages::STORAGE;
        }
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false },
        )
    }

    fn bind_group(
        device: &wgpu::Device,
        label: &'static str,
        layout: &wgpu::BindGroupLayout,
        buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        })
    }

    fn write<T: Pod>(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, items: &[T]) {
        let bytes: &[u8] = bytemuck::cast_slice(items);
        if bytes.len() as u64 > self.capacity {
            self.capacity = (bytes.len() as u64).next_power_of_two();
            self.buffer = Self::buffer(device, self.label, self.capacity, self.storage.is_some());
            if let Some((layout, group)) = &mut self.storage {
                *group = Self::bind_group(device, self.label, layout, &self.buffer);
            }
        }
        if !bytes.is_empty() {
            gpu_work::write_buffer(queue, &self.buffer, 0, bytes);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ImageInstance {
    rect: [f32; 4],
    params: [f32; 4],
    clip: [f32; 4],
    /// The part of the texture drawn (x, y, w, h in 0..1).
    uv: [f32; 4],
}

/// The bytes a texture of `size` takes, at four a pixel.
pub(crate) fn rgba_bytes((w, h): (u32, u32)) -> u64 {
    u64::from(w) * u64::from(h) * 4
}

/// An image uploaded to the GPU, kept while it's drawn.
struct GpuImage {
    bind_group: wgpu::BindGroup,
    used: bool,
    /// Rows go bottom up (a frame OpenGL drew), so it's sampled upside down.
    flip: bool,
    /// The pixels' size: a blob decoded again bigger (shown larger than before)
    /// is uploaded again.
    size: (u32, u32),
    /// Its pixels are a texture of its own, not a shader node's or a shared frame's.
    own: bool,
}

/// A picture being uploaded a strip of rows at a time, ahead of being shown
/// ([`Renderer::upload_ahead`]).
struct Partial {
    texture: wgpu::Texture,
    size: (u32, u32),
    /// Rows written so far, from the top.
    rows: u32,
}

/// A surface's dma-buf, imported once and sampled in place for as long as the
/// surface keeps it. Each frame drawn into it gets a bind group of its own
/// ([`Renderer::upload`]), never this import's alone: see there.
struct SharedImage {
    buffer: std::sync::Weak<crate::surface::SharedBuffer>,
    /// Which surface's buffers it's one of ([`crate::surface::SharedBuffer::set`]).
    set: u64,
    planes: Planes,
}

/// A dma-buf's planes as textures.
#[derive(Clone)]
pub(crate) enum Planes {
    /// RGBA, drawn as it is.
    Rgba(wgpu::TextureView),
    /// Video, converted to RGBA ([`crate::yuv`]) before it's drawn.
    Nv12 { luma: wgpu::TextureView, chroma: wgpu::TextureView, colour: protocol::surface::Colour, ten: bool },
    /// Video in columns, converted the same: each column's luma and chroma.
    Columns(std::sync::Arc<[crate::yuv::Column]>, crate::surface::Columns),
}

/// A text item's paragraphs, kept across frames: a new text reshapes only the
/// paragraphs that changed, and only those that show are laid out.
struct CachedText {
    paras: Paragraphs,
    /// A label's icon, drawn on its own (see [`crate::fonts::set_label`]): which
    /// icon at what size, its buffer, and where it goes from the text's top left.
    icon: Option<(char, f32, glyphon::Buffer, (f32, f32))>,
    /// How far below the text's top what shows starts (the part above its clip,
    /// as in a scrolled text area), where its buffer's rows start.
    from: f32,
    used: bool,
}

pub struct Renderer {
    format: wgpu::TextureFormat,
    /// Quads with a gradient; `full_pipeline` for those that need the full
    /// shader ([`full_kind`]).
    pipeline: wgpu::RenderPipeline,
    full_pipeline: wgpu::RenderPipeline,
    /// Quads with corners of their own and no gradient ([`Pipe::Exact`]).
    exact_pipeline: wgpu::RenderPipeline,
    /// Quads with a border in dashes or dots, or bars, and no gradient
    /// ([`Pipe::Dashed`], [`Pipe::DashedRound`]).
    dashed_pipeline: wgpu::RenderPipeline,
    dashed_round_pipeline: wgpu::RenderPipeline,
    /// Quads with a gradient border, and those that need the full shader.
    border_pipeline: wgpu::RenderPipeline,
    border_image_pipeline: wgpu::RenderPipeline,
    border_full_pipeline: wgpu::RenderPipeline,
    /// Quads of a single colour: nearly all of them, with far less to pass from
    /// vertex to fragment.
    plain_pipeline: wgpu::RenderPipeline,
    /// Draws the backdrop (see [`crate::backdrop`]): triangles whose corners carry
    /// its colours, opaque, with only the dither worked out per pixel.
    backdrop_pipeline: wgpu::RenderPipeline,
    /// The same with grain over it, for a backdrop that has some.
    backdrop_grain_pipeline: wgpu::RenderPipeline,
    backdrop_vertices: wgpu::Buffer,
    backdrop_capacity: usize,
    /// What the backdrop in `backdrop_vertices` (`backdrop_count` of them) was made
    /// for, kept while it stays the same.
    backdrop_key: Option<BackdropKey>,
    backdrop_count: u32,
    /// Whether that backdrop has grain, so draws with `backdrop_grain_pipeline`.
    backdrop_grain: bool,
    /// Draws the backdrop from [`BackdropCache`] when it's ready.
    backdrop_cached_pipeline: wgpu::RenderPipeline,
    backdrop_cache_layout: wgpu::BindGroupLayout,
    backdrop_cache: BackdropCache,
    /// Use [`BackdropCache`] (the default), or draw the mesh every frame, to compare.
    cache_backdrop: bool,
    /// Leave a full-screen background out, clearing to transparent where it shows:
    /// the KMS backend shows it on a plane of its own under the frame (#715).
    transparent_backdrop: bool,
    /// Groups with effects (see [`crate::groups`]).
    pub(crate) groups: crate::group_draw::Groups,
    /// The next [`Renderer::draw_to`] that draws over its target clears it first: a
    /// group's texture.
    pub(crate) fresh: bool,
    /// Draws snow over the backdrop (see [`crate::background`] and `particles.wgsl`):
    /// the time and scale in `particles_uniform`, and which flakes to draw in
    /// `particle_ids`, one number an instance.
    particles_pipeline: wgpu::RenderPipeline,
    particles_uniform: wgpu::Buffer,
    particles_bind_group: wgpu::BindGroup,
    /// How many flakes cover the frame: 0 for no snow ([`Renderer::prepare_particles`]).
    particle_count: u32,
    /// The time, scale and frame size [`Renderer::prepare_particles`] got ready.
    particle_frame: (f32, f32, (u32, u32)),
    /// The time and scale in `particles_uniform`.
    particle_uniform: Option<(f32, f32, Option<crate::night::Matrix>)>,
    /// See [`Renderer::set_tint`].
    tint: Option<crate::night::Matrix>,
    /// Flake numbers, in runs: all of them, then those meeting each rectangle
    /// [`Renderer::place_particles`] was given this frame (`particle_runs`), as
    /// `particle_list` holds them.
    particle_ids: wgpu::Buffer,
    particle_capacity: usize,
    particle_list: Vec<u32>,
    /// How many flakes the run of all of them at the start of `particle_list` (and
    /// of `particle_ids`, as uploaded) holds.
    particle_all: u32,
    /// Where the flakes are, for `place_particles`, while the snow stays put.
    particle_index: Option<crate::background::FlakeIndex>,
    /// Each rectangle's run in `particle_ids` (physical pixels, x, y, w, h).
    particle_runs: Vec<([u32; 4], std::ops::Range<u32>)>,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// The globals for an alias at each origin (and frame size), and whether this
    /// frame used them: a buffer each, as writes to one buffer before a submit all
    /// land before it, and keyed by origin, as what's written for one never changes.
    alias_globals: HashMap<AliasKey, (wgpu::Buffer, wgpu::BindGroup, bool)>,
    /// Likewise the globals for each transformed layer drawn this frame: its
    /// transform (physical px), at each target origin and size.
    xf_globals: HashMap<XfKey, (wgpu::Buffer, wgpu::BindGroup, bool)>,
    /// Plain quads' instances, and gradient quads'.
    instances: Instances,
    gradient_instances: Instances,
    border_instances: Instances,

    image_pipeline: wgpu::RenderPipeline,
    /// Shader nodes' effects, rendered into textures drawn as images.
    /// Layers drawn elsewhere (the background plane's), whose pictures and shader
    /// textures frames keep though they don't draw them ([`Renderer::hold`]).
    held: Vec<crate::scene::Layer>,
    shaders: crate::shader::ShaderRunner,
    image_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    image_instances: wgpu::Buffer,
    image_capacity: usize,
    /// Uploaded images by blob hash.
    images: HashMap<String, GpuImage>,
    /// Pictures part uploaded, by blob ([`Renderer::upload_ahead`]).
    partial: HashMap<String, Partial>,
    /// Surfaces' dma-bufs, by [`crate::surface::SharedBuffer::id`].
    shared: HashMap<u64, SharedImage>,
    /// Dma-bufs that wouldn't import, so it's said once each.
    unshareable: HashMap<u64, std::sync::Weak<crate::surface::SharedBuffer>>,
    /// Each video surface's latest frame as RGBA, by buffer set: one target per
    /// surface rather than one per buffer, as the Pi's GPU memory is scarce.
    /// Converting the next frame into it is safe, as the queue runs in order.
    video_targets: HashMap<u64, wgpu::TextureView>,
    /// Converts video frames, made when the first one arrives.
    nv12: Option<crate::yuv::Nv12Converter>,
    columns: Option<crate::yuv::ColumnConverter>,

    font_system: FontSystem,
    swash_cache: SwashCache,
    viewport: Viewport,
    /// Gradient text's paints, this frame's.
    paints: Paints,
    atlas: TextAtlas,
    /// One text renderer per layer, so text draws in stacking order.
    text_renderers: Vec<TextRenderer>,
    texts: HashMap<(NodeId, u32), CachedText>,
    /// Large text, drawn from its glyphs' outlines (see [`crate::curves`]).
    curves: crate::curves::Curves,
    /// Those that stay the same, kept as pixels.
    stills: crate::stills::Stills,
    /// Tint text by how it's drawn: glyphon's atlas blue, curves orange.
    curve_overlay: bool,
    /// Text this size and above (physical px) is drawn from its curves.
    curve_threshold: f32,
    text_weight: f32,

    /// The layout of group 0 (the globals), which the compositing pipeline shares.
    globals_layout: wgpu::BindGroupLayout,
    /// Draw each layer into a buffer of its own and put the frame together from them
    /// (see [`crate::buffered`]), rather than drawing every layer onto the target.
    buffered: bool,
    /// How, while buffered.
    buffering: Buffering,
    /// GPU time spent on layer updates since [`Renderer::take_layer_gpu`], when
    /// [`Buffering::time_layers`] is on.
    layer_gpu: std::time::Duration,
    /// The layers' buffers while buffered; dropped, with their textures, when not.
    layers: Option<crate::buffered::LayerBuffers>,
    /// Not buffered, the buffers of layers with an effect (windows animating), while
    /// any has one: temporary textures, dropped when the effects end.
    effects: Option<crate::buffered::LayerBuffers>,
    /// Draw only the parts of quads, and of the backdrop, that no opaque quad in
    /// front covers (see [`crate::occlusion`]). On unless comparing.
    occlude: bool,
    /// Draw single-colour quads with the plain pipeline. On unless comparing: off,
    /// every quad goes through the gradient one.
    plain_quads: bool,
    /// Draw plain quads' insides with the shader's fill-only path (see [`solid_part`]).
    solid: bool,
}

/// Choices in how the buffered compositor works (see [`crate::buffered`]), to compare
/// them: off, it copies every buffer blended and draws every layer into its buffer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Buffering {
    /// Copy the opaque middle of each buffer (a window's body) without blending, and
    /// only its edges blended: the GPU needn't read what's beneath.
    pub opaque: bool,
    /// Root children whose layers are drawn straight onto the frame, in their place in
    /// the stacking order, rather than into buffers: a window being resized, which
    /// changes all over every frame, so a buffer only adds a copy.
    pub direct: Vec<NodeId>,
    /// Benches only: wait for each layer drawn into its buffer as it's submitted,
    /// and add the time to [`Renderer::take_layer_gpu`], so a frame's layer updates
    /// and its composite can be timed apart. It stops the CPU and GPU overlapping
    /// while layers are drawn, so it isn't for use.
    pub time_layers: bool,
    /// Redraw a small change in a layer's buffer as before: one pass over the whole
    /// buffer, loading it, scissored to the change. Off, the change is drawn into a
    /// scratch texture the size of the change and copied in (see
    /// [`crate::buffered`]), which on the Pi costs what the change covers rather
    /// than 0.6 ms per MB of buffer. For comparing the two.
    pub load_partial: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FrameStats {
    /// Quads and text items drawn this frame. Buffered, only the layers drawn again
    /// count, not those reused from their buffers.
    pub quads: usize,
    pub texts: usize,
    pub layers: usize,
    /// Buffered: the layers shown from their buffers without drawing them again.
    pub cached: usize,
    /// Physical pixels the quad and backdrop shaders ran on: over the pixels
    /// redrawn, how many times each was shaded beneath the text.
    pub shaded: u64,
    /// Snowflakes drawn: each once per rectangle of the frame it's drawn in.
    pub flakes: u64,
    /// Quad draws by pipeline, plain, gradient and border: a quad once per piece
    /// of it that shows.
    pub pipes: [usize; 3],
    /// Buffered: the layers whose change was drawn into the scratch texture and
    /// copied into their buffer, not redrawn in place.
    pub scratched: usize,
    /// The CPU shaping text (or laying shaped text out again at a new width or
    /// size).
    pub shape: std::time::Duration,
    /// The CPU preparing text's glyphs: rasterizing those not in the atlas yet (a
    /// size not drawn before has none there) and growing the atlas when it fills.
    pub glyphs: std::time::Duration,
    /// Curve instances drawn: glyphs of large or transformed text drawn from
    /// their curves (see [`crate::curves`]), and vector paths.
    pub curves: usize,
    /// Curve glyphs and paths copied from where they were drawn before (see
    /// [`crate::stills`]).
    pub stills: usize,
    /// Those of them drawn soft, that another frame of the same could draw sharp.
    pub soft: usize,
}

impl FrameStats {
    /// Add `other`'s quad draws by pipeline, its curve instances and its text
    /// times, to these.
    pub(crate) fn add_pipes(&mut self, other: &FrameStats) {
        for (n, d) in self.pipes.iter_mut().zip(other.pipes) {
            *n += d;
        }
        self.curves += other.curves;
        self.stills += other.stills;
        self.soft += other.soft;
        self.shape += other.shape;
        self.glyphs += other.glyphs;
    }
}

impl Renderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("quad"),
                source: wgpu::ShaderSource::Wgsl(QUAD_WGSL.into()),
            },
        );
        let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&Globals::new([1.0, 1.0], [0.0; 2], None)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("quad globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("quad globals"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        // The gradient and border pipelines' fragment shaders read each quad's
        // colours and stops from its instance buffer, bound as storage, instead of
        // taking them from the vertex shader: on the Pi 4 every value passed from vertex to
        // fragment is loaded at the start of the fragment shader and kept, so 15
        // vec4s of them leave too few registers to run four threads.
        let instance_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("quad instances"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let read_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad, reading its instances"),
            bind_group_layouts: &[Some(&bgl), Some(&instance_bgl)],
            immediate_size: 0,
        });
        let plain_attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        // Only what the vertex shader reads: the fragment shader reads the rest.
        let gradient_attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        // With QUAD_SHADER_NAMES set, each quad pipeline's fragment entry point
        // is printed (stderr) just before it's made: on the Pi, Mesa compiles it
        // then, and with V3D_DEBUG=shaderdb prints its numbers, threads among
        // them, under no name of ours (html-bench --shaders, tools/pi-html-bench).
        let shader_names = std::env::var_os("QUAD_SHADER_NAMES").is_some();
        let quad_pipeline = |label,
                             layout: &wgpu::PipelineLayout,
                             vertex_entry,
                             entry_point,
                             blend,
                             stride,
                             attributes: &[wgpu::VertexAttribute]| {
            if shader_names {
                eprintln!("quad shader: {entry_point}");
            }
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vertex_entry),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: stride,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes,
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
                        entry_point: Some(entry_point),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let pipeline = quad_pipeline(
            "quad gradient",
            &read_layout,
            "vs_main",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<GradientInstance>() as u64,
            &gradient_attributes,
        );
        let full_pipeline = quad_pipeline(
            "quad gradient full",
            &read_layout,
            "vs_main",
            "fs_full",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<GradientInstance>() as u64,
            &gradient_attributes,
        );
        let exact_pipeline = quad_pipeline(
            "quad exact corners",
            &read_layout,
            "vs_main",
            "fs_exact",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<GradientInstance>() as u64,
            &gradient_attributes,
        );
        let dashed_pipeline = quad_pipeline(
            "quad dashed",
            &read_layout,
            "vs_main",
            "fs_dashed",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<GradientInstance>() as u64,
            &gradient_attributes,
        );
        let dashed_round_pipeline = quad_pipeline(
            "quad dashed round",
            &read_layout,
            "vs_main",
            "fs_dashed_round",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<GradientInstance>() as u64,
            &gradient_attributes,
        );
        let border_attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let border_pipeline = quad_pipeline(
            "quad border",
            &read_layout,
            "vs_border",
            "fs_border",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<BorderInstance>() as u64,
            &border_attributes,
        );
        let border_image_pipeline = quad_pipeline(
            "quad border image",
            &read_layout,
            "vs_border",
            "fs_border_image",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<BorderInstance>() as u64,
            &border_attributes,
        );
        let border_full_pipeline = quad_pipeline(
            "quad border full",
            &read_layout,
            "vs_border",
            "fs_border_full",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<BorderInstance>() as u64,
            &border_attributes,
        );
        let plain_pipeline = quad_pipeline(
            "quad",
            &layout,
            "vs_plain",
            "fs_plain",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            std::mem::size_of::<QuadInstance>() as u64,
            &plain_attributes,
        );

        let backdrop_shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("backdrop"),
                source: wgpu::ShaderSource::Wgsl(BACKDROP_WGSL.into()),
            },
        );
        let backdrop_attributes =
            wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let backdrop_with = |label: &str, vs: &str, fs: &str| {
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &backdrop_shader,
                        entry_point: Some(vs),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<backdrop::Vertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &backdrop_attributes,
                        })],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &backdrop_shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        // Opaque, so it replaces what's there and blends with nothing.
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let backdrop_pipeline = backdrop_with("backdrop", "vs_main", "fs_main");
        let backdrop_cache_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop cache"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let backdrop_cached_pipeline = gpu_work::pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("backdrop cached"),
                layout: Some(&device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("backdrop cached"),
                    bind_group_layouts: &[Some(&bgl), Some(&backdrop_cache_layout)],
                    immediate_size: 0,
                })),
                vertex: wgpu::VertexState {
                    module: &backdrop_shader,
                    entry_point: Some("vs_cached"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &backdrop_shader,
                    entry_point: Some("fs_cached"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            },
        );
        let backdrop_grain_pipeline = backdrop_with("backdrop grain", "vs_grain", "fs_grain");
        let backdrop_capacity = 64;
        let backdrop_vertices = Self::backdrop_buffer(device, backdrop_capacity);

        let particles_shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("particles"),
                source: wgpu::ShaderSource::Wgsl(include_str!("particles.wgsl").into()),
            },
        );
        let particles_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("particles"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let particles_uniform = gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("particles"),
                size: std::mem::size_of::<ParticleUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );
        let particles_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("particles"),
            layout: &particles_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: particles_uniform.as_entire_binding() }],
        });
        let particles_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particles"),
            bind_group_layouts: &[Some(&bgl), Some(&particles_layout)],
            immediate_size: 0,
        });
        let particles_pipeline = gpu_work::pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("particles"),
                layout: Some(&particles_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &particles_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: 4,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![0 => Uint32],
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &particles_shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            },
        );
        let instances =
            Instances::new(device, "quad instances", 256 * std::mem::size_of::<QuadInstance>() as u64);
        let gradient_instances = Instances::readable(
            device,
            "gradient instances",
            16 * std::mem::size_of::<GradientInstance>() as u64,
            &instance_bgl,
        );
        let border_instances = Instances::readable(
            device,
            "border instances",
            16 * std::mem::size_of::<BorderInstance>() as u64,
            &instance_bgl,
        );

        let image_shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("image"),
                source: wgpu::ShaderSource::Wgsl(include_str!("image.wgsl").into()),
            },
        );
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let image_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image"),
            bind_group_layouts: &[Some(&bgl), Some(&image_layout)],
            immediate_size: 0,
        });
        let image_attributes =
            wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let image_pipeline = gpu_work::pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("image"),
                layout: Some(&image_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &image_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<ImageInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &image_attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &image_shader,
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
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let image_capacity = 16;
        let image_instances = Self::image_buffer(device, image_capacity);

        // Its text can be filled with gradients (paint.wgsl).
        let cache = Cache::with_paint(device, PAINT_WGSL);
        let mut viewport = Viewport::new(device, &cache);
        let atlas = TextAtlas::new(device, queue, &cache, format);
        let paints = Paints::new(device, cache.clone(), &mut viewport);

        let mut r = Renderer {
            format,
            pipeline,
            full_pipeline,
            exact_pipeline,
            dashed_pipeline,
            dashed_round_pipeline,
            plain_pipeline,
            border_pipeline,
            border_image_pipeline,
            border_full_pipeline,
            occlude: true,
            plain_quads: true,
            solid: true,
            backdrop_pipeline,
            backdrop_grain_pipeline,
            backdrop_vertices,
            backdrop_capacity,
            backdrop_key: None,
            backdrop_count: 0,
            backdrop_grain: false,
            backdrop_cached_pipeline,
            backdrop_cache_layout,
            backdrop_cache: BackdropCache::default(),
            cache_backdrop: true,
            transparent_backdrop: false,
            groups: crate::group_draw::Groups::default(),
            fresh: false,
            particles_pipeline,
            particles_uniform,
            particles_bind_group,
            particle_count: 0,
            particle_frame: (0.0, 1.0, (1, 1)),
            particle_uniform: None,
            tint: None,
            particle_ids: Self::particle_buffer(device, 1024),
            particle_capacity: 1024,
            particle_list: Vec::new(),
            particle_all: 0,
            particle_index: None,
            particle_runs: Vec::new(),
            globals,
            alias_globals: HashMap::new(),
            xf_globals: HashMap::new(),
            bind_group,
            instances,
            gradient_instances,
            border_instances,
            image_pipeline,
            shaders: crate::shader::ShaderRunner::new(device),
            held: Vec::new(),
            image_layout,
            sampler,
            image_instances,
            image_capacity,
            images: HashMap::new(),
            partial: HashMap::new(),
            shared: HashMap::new(),
            unshareable: HashMap::new(),
            video_targets: HashMap::new(),
            nv12: None,
            columns: None,
            font_system: crate::fonts::system(),
            swash_cache: SwashCache::new(),
            curves: crate::curves::Curves::new(device, &bgl, &paints.layout, format),
            stills: crate::stills::Stills::new(device, &bgl, format),
            viewport,
            paints,
            atlas,
            text_renderers: Vec::new(),
            curve_overlay: false,
            curve_threshold: crate::curves::THRESHOLD,
            text_weight: 0.0,
            texts: HashMap::new(),
            globals_layout: bgl,
            buffered: false,
            buffering: Buffering::default(),
            layer_gpu: std::time::Duration::ZERO,
            layers: None,
            effects: None,
        };
        r.grow_atlas(device, queue);
        r
    }

    /// Grow the glyph atlas to [`ATLAS_SIZE`] now, while it holds no glyphs. glyphon
    /// starts it at 256 pixels square and doubles it when a frame's glyphs don't
    /// fit, rasterizing every glyph it holds again into the bigger one: on the Pi,
    /// opening an HTML email took the desktop's full atlas from 1024 to 2048 and
    /// spent 250 ms on glyphs in one frame. One glyph too big for a smaller atlas,
    /// prepared and then let go, grows it straight there; the glyph is the first
    /// evicted when room is needed.
    fn grow_atlas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        use glyphon::{Attrs, Buffer, Metrics, Shaping};
        // An M this size is about 1200 pixels square: over 1024, within 2048.
        let size = ATLAS_SIZE as f32 * 0.8;
        let fonts = &mut self.font_system;
        let mut buffer = Buffer::new(fonts, Metrics::new(size, size * 1.2));
        buffer.set_size(Some(size * 2.0), Some(size * 2.0));
        buffer.set_text("M", &Attrs::new(), Shaping::Basic, None);
        buffer.shape_until_scroll(fonts, false);
        let mut renderer =
            TextRenderer::new(&mut self.atlas, device, wgpu::MultisampleState::default(), None);
        let area = TextArea {
            buffer: &buffer,
            left: 0.0,
            top: 0.0,
            scale: 1.0,
            bounds: TextBounds { left: 0, top: 0, right: size as i32 * 2, bottom: size as i32 * 2 },
            default_color: Color::rgb(255, 255, 255),
            custom_glyphs: &[],
            paint: 0,
        };
        self.viewport.update(queue, Resolution { width: size as u32 * 2, height: size as u32 * 2 });
        if let Err(e) = renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            [area],
            &mut self.swash_cache,
        ) {
            log::warn!("growing the glyph atlas: {e}");
        }
        self.atlas.trim();
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Draw buffered (see [`crate::buffered`]) or straight onto the target. Turning it
    /// off frees the layers' buffers. The picture is the same either way but for
    /// rounding at soft edges, so a backend keeping old frames redraws them whole
    /// after a switch rather than leave a mix.
    pub fn set_buffered(&mut self, on: bool) {
        self.buffered = on;
        if !on {
            self.layers = None;
        }
    }

    /// The fonts text is drawn with: what to measure it with, by [`crate::fonts::like`].
    pub fn fonts(&self) -> &FontSystem {
        &self.font_system
    }

    /// Show frames through the colour matrix `m` (see [`crate::night`]), or as they
    /// are. While there's one, frames are put together from layers' buffers, buffered
    /// or not. The target still holds the old colours, so it needs redrawing whole.
    pub fn set_tint(&mut self, m: Option<crate::night::Matrix>) {
        self.tint = m;
    }

    pub fn tint(&self) -> Option<crate::night::Matrix> {
        self.tint
    }

    /// Draw without the tint until it's set again: layers into their buffers.
    pub(crate) fn take_tint(&mut self) -> Option<crate::night::Matrix> {
        self.tint.take()
    }

    /// Whether frames are put together from layers' buffers; when not, those kept
    /// are freed.
    fn layered(&mut self) -> bool {
        let layered = self.buffered || self.tint.is_some();
        if !layered {
            self.layers = None;
        }
        layered
    }

    /// Draw only what opaque quads leave showing (the default), or every quad
    /// whole, to compare.
    pub fn set_occlusion(&mut self, on: bool) {
        self.occlude = on;
    }

    /// Draw single-colour quads with their own, lighter pipeline (the default), or
    /// with the gradient one, to compare.
    pub fn set_plain_quads(&mut self, on: bool) {
        self.plain_quads = on;
    }

    /// Leave out a full-screen background without snow, clearing to transparent
    /// where it shows, for a plane under the frame to show it (#715). Frames come
    /// out premultiplied, partly transparent wherever something over the background
    /// is (shadows, anti-aliased edges).
    pub fn set_transparent_backdrop(&mut self, on: bool) {
        self.transparent_backdrop = on;
    }

    /// See [`Renderer::set_transparent_backdrop`].
    pub fn transparent_backdrop(&self) -> bool {
        self.transparent_backdrop
    }

    /// Draw a still gradient backdrop once into a texture and from it after (the
    /// default; see [`BackdropCache`]), or its mesh every frame, to compare.
    pub fn set_backdrop_cache(&mut self, on: bool) {
        self.cache_backdrop = on;
        if !on {
            self.backdrop_cache = BackdropCache::default();
        }
    }

    /// Draw the part of a plain quad inside its fill as the fill alone (the
    /// default), or every pixel of it through the whole shader, to compare.
    pub fn set_solid_insides(&mut self, on: bool) {
        self.solid = on;
    }

    /// Tint text by how it's drawn: atlas text blue, curve text orange.
    /// Buffered windows are drawn again with it.
    pub fn set_curve_overlay(&mut self, on: bool) {
        if on != self.curve_overlay {
            self.curve_overlay = on;
            self.layers = None;
        }
    }

    pub fn curve_overlay(&self) -> bool {
        self.curve_overlay
    }

    /// Draw text from its curves at `px` physical pixels and above, rather than at
    /// [`crate::curves::THRESHOLD`]: to compare the two ways (`f32::INFINITY` for
    /// glyphon only) and tune the threshold.
    pub fn set_curve_threshold(&mut self, px: f32) {
        if px != self.curve_threshold {
            self.curve_threshold = px;
            self.layers = None;
        }
    }

    pub fn curve_threshold(&self) -> f32 {
        self.curve_threshold
    }

    /// Draw dark text heavier, from 0 (as it is) to 2 ([`crate::curves::boost`]).
    /// Buffered windows are drawn again with it.
    pub fn set_text_weight(&mut self, weight: f32) {
        if weight != self.text_weight {
            self.text_weight = weight;
            self.layers = None;
            self.stills.forget();
        }
    }

    pub fn text_weight(&self) -> f32 {
        self.text_weight
    }

    /// For profiling: see [`crate::curves::Curves::set_probe`].
    pub fn set_curve_probe(&mut self, device: &wgpu::Device, probe: u32, density: f32) {
        self.curves.set_probe(device, probe, density);
        self.stills.forget();
        self.layers = None;
    }

    /// See [`crate::curves::Curves::band_stats`].
    pub fn curve_band_stats(&self) -> (f32, usize) {
        self.curves.band_stats()
    }

    /// Keep the pixels of curves that stay the same (the default), or draw them all
    /// every frame: to compare the two.
    pub fn set_still_curves(&mut self, on: bool) {
        self.stills.set_on(on);
        self.layers = None;
    }

    /// Bytes still curves' pixels take, and how many are kept.
    pub fn still_curves(&self) -> (u64, usize) {
        self.stills.kept()
    }

    /// Glyphs whose curves are cached for large text, and the bytes their
    /// textures take.
    pub fn curve_cache(&self) -> (usize, u64) {
        (self.curves.len(), self.curves.texture_bytes())
    }

    pub fn buffered(&self) -> bool {
        self.buffered
    }

    /// How to draw while buffered, from the next frame.
    pub fn set_buffering(&mut self, b: Buffering) {
        self.buffering = b;
    }

    pub(crate) fn buffering(&self) -> &Buffering {
        &self.buffering
    }

    /// With [`Buffering::time_layers`] on, the GPU time layer updates took since the
    /// last call (submission to done, each waited for), and start again from zero.
    pub fn take_layer_gpu(&mut self) -> std::time::Duration {
        std::mem::take(&mut self.layer_gpu)
    }

    pub(crate) fn add_layer_gpu(&mut self, d: std::time::Duration) {
        self.layer_gpu += d;
    }

    /// The memory the layers' buffers take, in bytes: 0 when not buffered.
    pub fn buffer_bytes(&self) -> u64 {
        self.layers.as_ref().map_or(0, crate::buffered::LayerBuffers::bytes)
    }

    /// The memory the textures of groups with effects take, in bytes, and how many
    /// the last frame drew rather than kept (see [`crate::groups`]).
    pub fn groups(&self) -> (u64, usize) {
        (self.groups.bytes(), self.groups.drawn())
    }

    /// The memory the temporary textures of animating windows take while not
    /// buffered, in bytes: 0 once no layer has an effect.
    pub fn effect_bytes(&self) -> u64 {
        self.effects.as_ref().map_or(0, crate::buffered::LayerBuffers::bytes)
    }

    /// The GPU memory its textures take, by kind, each texture in one: every kind but
    /// the display's own buffers and the frames services share, which it only borrows.
    pub fn gpu_memory(&self) -> protocol::scene::CompositorGpuMemory {
        let layers = |l: &Option<crate::buffered::LayerBuffers>| {
            l.as_ref().map_or(0, |l| l.bytes() + l.scratch_bytes())
        };
        let images = self.images.values().filter(|i| i.own).map(|i| rgba_bytes(i.size)).sum::<u64>();
        let backdrop = self.backdrop_cache.texture.as_ref().map_or(0, |(size, _, _)| rgba_bytes(*size));
        let converted = self.video_targets.values().map(|v| {
            let size = v.texture().size();
            rgba_bytes((size.width, size.height))
        });
        protocol::scene::CompositorGpuMemory {
            windows: layers(&self.layers),
            images: images + self.partial_bytes() as u64 + self.shaders.picture_bytes(),
            text: self.atlas.texture_bytes() + self.curves.texture_bytes() + self.stills.kept().0,
            effects: layers(&self.effects) + self.groups.bytes() + self.shaders.target_bytes() + backdrop,
            surfaces: converted.sum(),
            ..Default::default()
        }
    }

    /// Put the frame together with [`crate::buffered`] for its layers with effects,
    /// when not buffered: returns `None` (and frees their textures) if none has one.
    #[allow(clippy::too_many_arguments)]
    fn render_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: Target<'_>,
        frame: (u32, u32, f32),
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> Option<FrameStats> {
        if !list.layers.iter().any(|l| l.effect.is_some()) {
            self.effects = None;
            return None;
        }
        let (w, h, scale) = frame;
        let mut fx = self.effects.take().unwrap_or_else(|| crate::buffered::LayerBuffers::new(device, self));
        let stats = fx.render(true, self, device, queue, encoder, target, (w, h), scale, list, clear, damage);
        self.effects = Some(fx);
        Some(stats)
    }

    /// [`Self::buffer_bytes`] by the root child each layer is drawn from (a
    /// window's frame): empty when not buffered.
    pub fn buffer_bytes_by_root(&self) -> HashMap<NodeId, u64> {
        self.layers.as_ref().map_or_else(HashMap::new, crate::buffered::LayerBuffers::bytes_by_root)
    }

    pub(crate) fn sampler_layout(&self) -> &wgpu::BindGroupLayout {
        &self.image_layout
    }

    pub(crate) fn globals_layout(&self) -> &wgpu::BindGroupLayout {
        &self.globals_layout
    }

    fn image_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("image instances"),
                size: (capacity * std::mem::size_of::<ImageInstance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }

    /// Upload `item`'s pixels unless they're already on the GPU. False if it has none.
    /// Upload as many of `img`'s rows as fit in `budget` bytes (at least one row
    /// when `budget` is a whole frame's, `full`), carrying on from where the last
    /// call for `blob` stopped, and take what was written off `budget`. Once every
    /// row is there the picture is kept as `blob`'s, as drawing it would have
    /// uploaded it, and this returns true: show it then.
    ///
    /// A 12 MP photo written whole holds up the GPU queue, and so every frame,
    /// for ~240 ms on a Pi 4 (#373); a strip a frame keeps frames coming.
    pub fn upload_ahead(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        blob: &str,
        img: &crate::image::Image,
        budget: &mut usize,
        full: usize,
    ) -> bool {
        let size = (img.width, img.height);
        if self.images.get(blob).is_some_and(|g| g.size == size) {
            self.partial.remove(blob);
            return true;
        }
        if self.partial.get(blob).is_none_or(|p| p.size != size) {
            let texture = gpu_work::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: Some("image"),
                    size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                },
            );
            self.partial.insert(blob.to_owned(), Partial { texture, size, rows: 0 });
        }
        let p = self.partial.get_mut(blob).expect("just made");
        let row = 4 * size.0 as usize;
        let fit = if *budget >= row || *budget < full { *budget / row } else { 1 };
        let n = (fit as u32).min(size.1 - p.rows);
        if n > 0 {
            let start = p.rows as usize * row;
            gpu_work::write_texture(
                queue,
                wgpu::TexelCopyTextureInfo {
                    texture: &p.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: p.rows, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &img.rgba[start..start + n as usize * row],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row as u32),
                    rows_per_image: Some(n),
                },
                wgpu::Extent3d { width: size.0, height: n, depth_or_array_layers: 1 },
            );
            p.rows += n;
            *budget = budget.saturating_sub(n as usize * row);
        }
        if p.rows < size.1 {
            return false;
        }
        let p = self.partial.remove(blob).expect("there");
        let view = p.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.image_bind_group("image", &view, device);
        // Drawn next frame: kept until then like an image drawn this one.
        self.images
            .insert(blob.to_owned(), GpuImage { bind_group, used: true, flip: false, size, own: true });
        true
    }

    /// Let go of part-uploaded pictures `keep` doesn't name.
    pub fn keep_partial(&mut self, keep: impl Fn(&str) -> bool) {
        self.partial.retain(|blob, _| keep(blob));
    }

    /// Bytes of pictures part uploaded.
    pub fn partial_bytes(&self) -> usize {
        self.partial.values().map(|p| 4 * p.size.0 as usize * p.size.1 as usize).sum()
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, item: &ImageItem, scale: f32) -> bool {
        if let Some(spec) = &item.shader {
            let size = (
                (item.rect.w * scale).round().max(1.0) as u32,
                (item.rect.h * scale).round().max(1.0) as u32,
            );
            let Some(view) = self.shaders.run(device, queue, spec, size, scale) else { return false };
            let bind_group = self.image_bind_group("shader node", &view, device);
            self.images.insert(
                item.blob.clone(),
                GpuImage { bind_group, used: true, flip: false, size, own: false },
            );
            return true;
        }
        let size = item.pixels.as_ref().map(|p| (p.width, p.height));
        if let Some(gpu) = self.images.get_mut(&item.blob)
            && (item.shared.is_some() || size.is_none_or(|s| s == gpu.size))
        {
            gpu.used = true;
            return true;
        }
        if let Some(buffer) = &item.shared {
            // A new bind group for every frame, though the dma-buf is one it has
            // shown before. The Pi 4's GPU can't sample a linear image, so its
            // Vulkan driver (Mesa's v3dv) copies the buffer into a tiled one the
            // first time a bind group sampling it is bound, then points that bind
            // group at the copy: bound again, it shows that first frame for good.
            // Each surface's buffers take turns, so reusing one bind group per
            // buffer cycled the window through stale frames.
            let Some(planes) = self.import_shared(device, buffer) else { return false };
            let size = (buffer.width, buffer.height);
            let (view, flip) = match planes {
                Planes::Rgba(view) => (view, true),
                // Video is converted as each frame arrives (a new blob), into the
                // surface's target, then drawn as any image is; its rows go top down.
                Planes::Nv12 { luma, chroma, colour, ten } => {
                    let target = self
                        .video_targets
                        .entry(buffer.set)
                        .or_insert_with(|| {
                            crate::yuv::Nv12Converter::target(device, size.0, size.1)
                                .create_view(&wgpu::TextureViewDescriptor::default())
                        })
                        .clone();
                    let converter = self.nv12.get_or_insert_with(|| crate::yuv::Nv12Converter::new(device));
                    converter.convert(device, queue, &luma, &chroma, (colour, ten), &target);
                    (target, false)
                }
                Planes::Columns(columns, format) => {
                    let target = self
                        .video_targets
                        .entry(buffer.set)
                        .or_insert_with(|| {
                            let (w, h) = crate::yuv::ColumnConverter::target_size(size, format.ten);
                            crate::yuv::Nv12Converter::target(device, w, h)
                                .create_view(&wgpu::TextureViewDescriptor::default())
                        })
                        .clone();
                    let converter =
                        self.columns.get_or_insert_with(|| crate::yuv::ColumnConverter::new(device));
                    converter.convert(device, queue, &columns, &format, size, &target);
                    (target, false)
                }
            };
            let bind_group = self.image_bind_group("shared image", &view, device);
            self.images
                .insert(item.blob.clone(), GpuImage { bind_group, used: true, flip, size, own: false });
            return true;
        }
        let Some(img) = &item.pixels else { return false };
        let size = wgpu::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 };
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("image"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        );
        gpu_work::write_texture(
            queue,
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &img.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * img.width),
                rows_per_image: Some(img.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.image_bind_group("image", &view, device);
        let size = (img.width, img.height);
        self.images
            .insert(item.blob.clone(), GpuImage { bind_group, used: true, flip: false, size, own: true });
        true
    }

    /// A bind group sampling `view` with the image pipeline's sampler.
    pub(crate) fn image_bind_group(
        &self,
        label: &str,
        view: &wgpu::TextureView,
        device: &wgpu::Device,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    /// Dma-buf `buffer`'s planes as textures to sample in place, imported the first
    /// time it's seen. None if it can't be imported (said once in the log).
    fn import_shared(
        &mut self,
        device: &wgpu::Device,
        buffer: &std::sync::Arc<crate::surface::SharedBuffer>,
    ) -> Option<Planes> {
        if let Some(s) = self.shared.get(&buffer.id) {
            return Some(s.planes.clone());
        }
        let planes = match shared_planes(device, buffer) {
            Ok(planes) => planes,
            Err(e) => {
                if self.unshareable.insert(buffer.id, std::sync::Arc::downgrade(buffer)).is_none() {
                    log::warn!("render: can't show a surface's dma-buf: {e}");
                }
                return None;
            }
        };
        let image = SharedImage {
            buffer: std::sync::Arc::downgrade(buffer),
            set: buffer.set,
            planes: planes.clone(),
        };
        self.shared.insert(buffer.id, image);
        Some(planes)
    }

    fn backdrop_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("backdrop vertices"),
                size: (capacity * std::mem::size_of::<backdrop::Vertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }

    /// Record one frame. `size` is the target size in physical pixels and
    /// `scale` the logical-to-physical factor.
    ///
    /// `damage` (logical pixels, see [`crate::damage`]) limits the frame to those
    /// rectangles: the target keeps its contents and only the damage is redrawn, each
    /// rectangle filled with the background and every layer drawn clipped to it. The
    /// target must hold the frame the damage was worked out against. `None` redraws
    /// everything.
    ///
    /// Buffered ([`Renderer::set_buffered`]), the layers that changed are drawn into
    /// their own buffers first, each submitted to `queue` on its own, and what's
    /// recorded into `encoder` puts the frame together from the buffers.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> FrameStats {
        self.begin_frame();
        let stats = if self.layered() {
            let mut layers =
                self.layers.take().unwrap_or_else(|| crate::buffered::LayerBuffers::new(device, self));
            let stats = layers.render(
                false,
                self,
                device,
                queue,
                encoder,
                Target::Whole(target),
                size,
                scale,
                list,
                clear,
                damage,
            );
            self.layers = Some(layers);
            stats
        } else if let Some(stats) = self.render_effects(
            device,
            queue,
            encoder,
            Target::Whole(target),
            (size.0, size.1, scale),
            list,
            clear,
            damage,
        ) {
            stats
        } else {
            self.draw(device, queue, encoder, target, size, scale, list, clear, damage, false)
        };
        self.end_frame();
        stats
    }

    /// Record a partial frame drawn through `aliases`: each a rectangle of the
    /// target (physical pixels) with a render target of its own that holds just
    /// it, as [`crate::alias`] describes. Each alias is cleared and drawn whole, so
    /// together they are the frame's damage. The target is `size` physical pixels.
    ///
    /// Buffered ([`Renderer::set_buffered`]), the buffers are put together in each
    /// alias as [`Renderer::render`] puts them together on the frame.
    #[allow(clippy::too_many_arguments)]
    pub fn render_aliased(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        aliases: &[Alias<'_>],
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
    ) -> FrameStats {
        self.begin_frame();
        let target = Target::Aliases(aliases);
        let stats = if self.layered() {
            let mut layers =
                self.layers.take().unwrap_or_else(|| crate::buffered::LayerBuffers::new(device, self));
            let stats =
                layers.render(false, self, device, queue, encoder, target, size, scale, list, clear, None);
            self.layers = Some(layers);
            stats
        } else if let Some(stats) =
            self.render_effects(device, queue, encoder, target, (size.0, size.1, scale), list, clear, None)
        {
            stats
        } else {
            self.draw_to(device, queue, encoder, target, size, scale, list, clear, None, false)
        };
        self.end_frame();
        stats
    }

    /// Start a frame: images and shaped text not drawn (or kept) before
    /// [`Renderer::end_frame`] are let go then.
    fn begin_frame(&mut self) {
        // The run of all the flakes stays, uploaded, from frame to frame.
        self.particle_list.truncate(self.particle_all as usize);
        self.particle_runs.clear();
        for g in self.alias_globals.values_mut() {
            g.2 = false;
        }
        for g in self.xf_globals.values_mut() {
            g.2 = false;
        }
        for gpu in self.images.values_mut() {
            gpu.used = false;
        }
        self.shaders.begin_frame();
        self.groups.begin_frame();
        for cached in self.texts.values_mut() {
            cached.used = false;
        }
        self.curves.begin_frame();
        self.stills.begin_frame();
    }

    fn end_frame(&mut self) {
        let held = std::mem::take(&mut self.held);
        for l in &held {
            self.keep(l);
        }
        self.held = held;
        self.alias_globals.retain(|_, g| g.2);
        self.xf_globals.retain(|_, g| g.2);
        self.images.retain(|_, gpu| gpu.used);
        self.shaders.end_frame();
        self.groups.end_frame();
        // A dma-buf stays imported while its surface holds it: each is shown again
        // a few frames later.
        self.shared.retain(|_, s| s.buffer.strong_count() > 0);
        let shared = &self.shared;
        self.unshareable.retain(|_, b| b.strong_count() > 0);
        self.video_targets.retain(|set, _| shared.values().any(|s| s.set == *set));
        self.texts.retain(|_, c| c.used);
        self.atlas.trim();
        self.curves.end_frame();
        self.stills.end_frame();
    }

    /// Keep what `layers` draw (their pictures, shader textures and text) through
    /// every frame from now on, though frames leave them out: the background
    /// plane draws them (the globe's maps needn't be uploaded again each step).
    pub fn hold(&mut self, layers: Vec<crate::scene::Layer>) {
        self.held = layers;
    }

    /// Keep `layer`'s uploaded images and shaped text through this frame although it
    /// isn't drawn, for the next frame that draws it.
    pub(crate) fn keep(&mut self, layer: &crate::scene::Layer) {
        for t in &layer.texts {
            if let Some(c) = self.texts.get_mut(&(t.node, t.slot)) {
                c.used = true;
            }
        }
        for i in &layer.images {
            if let Some(gpu) = self.images.get_mut(&i.blob) {
                gpu.used = true;
            }
            if let Some(spec) = &i.shader {
                self.shaders.keep(spec);
            }
            if let Some(g) = &i.group {
                self.groups.keep(&i.blob);
                g.all_layers().for_each(|l| self.keep(l));
            }
        }
    }

    /// Set the globals for a target of `size`, and fill the backdrop's vertex buffer:
    /// what [`Renderer::draw_backdrop_with`] draws. Returns the colour to clear to, how many
    /// vertices the backdrop has (0 for none), and whether `list`'s very first quad is
    /// the background, so isn't to be drawn as a quad.
    ///
    /// A full-screen background isn't drawn as a quad, whose corner and clip work on
    /// every pixel cost ~27 ms a frame on a Pi 4 at 3440x1440. A flat one becomes the
    /// clear colour, which a tiled GPU applies for free; a gradient, the backdrop (see
    /// crate::backdrop). A `partial` frame keeps the target's old contents, so it gets
    /// a backdrop either way: a fill over the whole target, in the background (or
    /// `clear`), which the frame's scissors limit to the damage.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        list: &DrawList,
        size: (u32, u32),
        scale: f32,
        clear: Rgba,
        partial: bool,
    ) -> (Rgba, u32, bool) {
        let (w, h) = size;
        self.set_globals(queue, size);
        let background = backdrop(list, size, scale);
        // On a plane of its own: left out, a full frame cleared and a partial one
        // filled with transparent (the backdrop replaces what's there, not blends).
        let elsewhere = self.transparent_backdrop && background.is_some() && list.particles.is_none();
        let clear = if elsewhere { Rgba::TRANSPARENT } else { background.map_or(clear, |q| q.color) };
        let key: Option<BackdropKey> = match background {
            Some(q) if q.gradient.is_some() && !elsewhere => {
                Some((phys(q.rect, scale), scale, q.color, q.gradient.clone(), self.tint))
            }
            _ if partial => Some(([0.0, 0.0, w as f32, h as f32], scale, clear, None, self.tint)),
            _ => None,
        };
        // Kept when there's none: a layer drawn into its own buffer has none.
        let Some(key) = key else { return (clear, 0, background.is_some()) };
        // The same backdrop as the last one drawn is in the buffer already: a ring
        // mesh is thousands of vertices, and any upload costs the Pi.
        if self.backdrop_key.as_ref() == Some(&key) {
            // Still since the frame before: worth drawing once into the cache.
            if self.cache_backdrop && key.3.is_some() && !self.backdrop_cache.ready_for(size) {
                self.fill_backdrop_cache(device, queue, size);
            }
        } else {
            self.backdrop_cache = BackdropCache::default();
            let (rect, scale, color, gradient, tint) = key.clone();
            let mut mesh = backdrop::mesh(rect, scale, color, gradient.as_ref());
            // The corners are linear light and so is what's drawn between them, so
            // tinting them tints it all.
            if let Some(m) = &tint {
                for v in &mut mesh {
                    v.color = crate::night::apply(m, v.color);
                }
            }
            if mesh.len() > self.backdrop_capacity {
                self.backdrop_capacity = mesh.len().next_power_of_two();
                self.backdrop_vertices = Self::backdrop_buffer(device, self.backdrop_capacity);
            }
            gpu_work::write_buffer(queue, &self.backdrop_vertices, 0, bytemuck::cast_slice(&mesh));
            self.backdrop_key = Some(key);
            self.backdrop_count = mesh.len() as u32;
            self.backdrop_grain = gradient.is_some_and(|g| g.grain > 0.0);
        }
        (clear, self.backdrop_count, background.is_some())
    }

    /// The globals for each of `aliases` of a target of `size`, for
    /// [`Renderer::globals_at`]: its origin.
    pub(crate) fn prepare_alias_globals(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        (w, h): (u32, u32),
        aliases: &[Alias<'_>],
    ) {
        for a in aliases {
            let key = ((a.rect[0], a.rect[1]), (w, h));
            if let Some(g) = self.alias_globals.get_mut(&key) {
                g.2 = true;
                continue;
            }
            let buffer = gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some("alias globals"),
                    size: std::mem::size_of::<Globals>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            );
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("alias globals"),
                layout: &self.globals_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
            });
            let origin = [a.rect[0] as f32, a.rect[1] as f32];
            gpu_work::write_buffer(
                queue,
                &buffer,
                0,
                bytemuck::bytes_of(&Globals::new([w as f32, h as f32], origin, None)),
            );
            self.alias_globals.insert(key, (buffer, bind_group, true));
        }
    }

    /// The globals bind group for a pass on a target of `size`, or on an alias of it
    /// at `origin` ([`Renderer::prepare_alias_globals`] made it ready).
    /// Make the globals for drawing through transform `xf` (physical px) on a target
    /// at `origin` (an alias's corner, or the frame's) of `size`.
    pub(crate) fn prepare_xf_globals(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        origin: Option<(u32, u32)>,
        (w, h): (u32, u32),
        xf: &Affine,
    ) {
        let key = (origin, (w, h), xf_key(xf));
        if let Some(g) = self.xf_globals.get_mut(&key) {
            g.2 = true;
            return;
        }
        let buffer = gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("transformed globals"),
                size: std::mem::size_of::<Globals>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        );
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("transformed globals"),
            layout: &self.globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        let at = origin.map_or([0.0; 2], |(x, y)| [x as f32, y as f32]);
        gpu_work::write_buffer(
            queue,
            &buffer,
            0,
            bytemuck::bytes_of(&Globals::new([w as f32, h as f32], at, Some(xf))),
        );
        self.xf_globals.insert(key, (buffer, bind_group, true));
    }

    pub(crate) fn globals_at(&self, origin: Option<(u32, u32)>, size: (u32, u32)) -> &wgpu::BindGroup {
        match origin {
            Some(o) => &self.alias_globals[&(o, size)].1,
            None => &self.bind_group,
        }
    }

    /// [`Renderer::globals_at`], or, drawn through `xf`, those
    /// [`Renderer::prepare_xf_globals`] made ready.
    pub(crate) fn globals_through(
        &self,
        origin: Option<(u32, u32)>,
        size: (u32, u32),
        xf: Option<&Affine>,
    ) -> &wgpu::BindGroup {
        match xf {
            Some(xf) => &self.xf_globals[&(origin, size, xf_key(xf))].1,
            None => self.globals_at(origin, size),
        }
    }

    /// [`Renderer::draw_backdrop_with`] in a pass on an alias at `origin`, or the frame.
    pub(crate) fn draw_backdrop_at(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        count: u32,
        origin: Option<(u32, u32)>,
        size: (u32, u32),
    ) {
        self.draw_backdrop_with(pass, count, self.globals_at(origin, size));
    }

    /// Draw the backdrop in `backdrop_vertices` whole into [`BackdropCache`], for a
    /// frame of `size`: in a submission of its own, before the frame's.
    fn fill_backdrop_cache(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, (w, h): (u32, u32)) {
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("backdrop cache"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // Drawn from the mesh, not from a cache for another size.
        self.backdrop_cache = BackdropCache::default();
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("backdrop cache") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("backdrop cache"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // The frame's own globals: its size, its corner at 0, 0.
            self.draw_backdrop_with(&mut pass, self.backdrop_count, &self.bind_group);
        }
        gpu_work::submit(queue, Some(encoder));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("backdrop cache"),
            layout: &self.backdrop_cache_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        self.backdrop_cache.texture = Some(((w, h), texture, bind_group));
    }

    /// The globals for a target of `size`, physical pixels.
    pub(crate) fn set_globals(&self, queue: &wgpu::Queue, (w, h): (u32, u32)) {
        gpu_work::write_buffer(
            queue,
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals::new([w as f32, h as f32], [0.0; 2], None)),
        );
    }

    /// Get `list`'s snow ready to draw on a target of `size` at `scale`: the time,
    /// and how many flakes (none without snow).
    pub(crate) fn prepare_particles(
        &mut self,
        queue: &wgpu::Queue,
        list: &DrawList,
        size: (u32, u32),
        scale: f32,
    ) {
        self.particle_count = 0;
        let Some(p) = list.particles else { return };
        let (w, h) = (size.0 as f32 / scale, size.1 as f32 / scale);
        self.particle_count = p.count(w, h);
        // Wrapped, so the shader's f32 sums keep their precision: the flakes take
        // new places once every PARTICLE_PERIOD, which in falling snow doesn't show.
        let time = p.time.rem_euclid(crate::background::PARTICLE_PERIOD);
        // A frame's snow is all one time, so this happens only between frames.
        if self.particle_frame != (time, scale, size) {
            self.particle_list.truncate(self.particle_all as usize);
            self.particle_runs.clear();
        }
        self.particle_frame = (time, scale, size);
        // Paused snow is the same time frame after frame: an upload costs the Pi
        // more than drawing the few flakes a drag uncovers.
        if self.particle_uniform != Some((time, scale, self.tint)) {
            self.particle_uniform = Some((time, scale, self.tint));
            let white = [1.0; 4];
            let color = self.tint.map_or(white, |m| crate::night::apply(&m, white));
            gpu_work::write_buffer(
                queue,
                &self.particles_uniform,
                0,
                bytemuck::bytes_of(&ParticleUniform { time, scale, _pad: [0.0; 2], color }),
            );
        }
    }

    /// Work out which of the flakes [`Renderer::prepare_particles`] got ready meet
    /// each of `rects` (physical pixels on the frame, x, y, w, h), the rectangles
    /// snow will be drawn in, so each draws only those. Every flake is drawn in each
    /// rectangle otherwise, and its vertices cost the same whether or not the scissor
    /// leaves any of its pixels: on the Pi, a drag over paused snow redrew its
    /// thousand or so flakes for every rectangle, 2 ms more a frame than without.
    ///
    /// In fewer than [`CULL_FROM`] rectangles, each draws them all.
    ///
    /// Returns how many flakes the rectangles draw between them. Runs are added to
    /// the frame's, never moved, so a pass recorded after one call draws the right
    /// flakes when it's submitted after the next.
    pub(crate) fn place_particles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rects: &[[u32; 4]],
    ) -> u64 {
        let n = self.particle_count;
        if n == 0 {
            return 0;
        }
        let (time, scale, size) = self.particle_frame;
        // A pixel or two over, for the GPU's sin rounding apart from the CPU's.
        const MARGIN: f32 = 2.0;
        // Upload from here: what's before is in `particle_ids` already.
        let mut from = self.particle_list.len();
        if self.particle_all != n {
            self.particle_list.clear();
            self.particle_runs.clear();
            self.particle_list.extend(0..n);
            self.particle_all = n;
            from = 0;
        }
        // Drawing them all in a rectangle or two costs less than the upload.
        if rects.len() < CULL_FROM {
            self.upload_particles(device, queue, from);
            return u64::from(n) * rects.len() as u64;
        }
        let mut drawn = 0;
        for &rect in rects {
            if let Some((_, run)) = self.particle_runs.iter().find(|(r, _)| *r == rect) {
                drawn += u64::from(run.end - run.start);
                continue;
            }
            // Kept from frame to frame: paused snow's flakes stay put.
            let index = match &self.particle_index {
                Some(index) if index.key == (n, time, scale, size) => index,
                _ => self.particle_index.insert(crate::background::FlakeIndex::new(n, time, scale, size)),
            };
            let start = self.particle_list.len() as u32;
            index.meeting(rect.map(|v| v as f32), MARGIN, &mut self.particle_list);
            let end = self.particle_list.len() as u32;
            drawn += u64::from(end - start);
            self.particle_runs.push((rect, start..end));
        }
        self.upload_particles(device, queue, from);
        drawn
    }

    /// Upload `particle_list` from `from` on (what's before is uploaded), into a
    /// bigger buffer, all of it, if it no longer fits. Each upload costs, the Pi's
    /// most of all: so only what's new, if anything.
    fn upload_particles(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mut from: usize) {
        if self.particle_list.len() > self.particle_capacity {
            self.particle_capacity = self.particle_list.len().next_power_of_two();
            self.particle_ids = Self::particle_buffer(device, self.particle_capacity);
            from = 0;
        }
        if from < self.particle_list.len() {
            gpu_work::write_buffer(
                queue,
                &self.particle_ids,
                (from * 4) as u64,
                bytemuck::cast_slice(&self.particle_list[from..]),
            );
        }
    }

    /// The flakes to draw in `rect` (physical pixels on the frame): those
    /// [`Renderer::place_particles`] found meet it, or else all of them.
    fn particle_run(&self, rect: [u32; 4]) -> std::ops::Range<u32> {
        self.particle_runs
            .iter()
            .find(|(r, _)| *r == rect)
            .map_or(0..self.particle_count, |(_, run)| run.clone())
    }

    fn particle_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("particle ids"),
                size: (capacity * 4) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }

    /// Draw the snow [`Renderer::prepare_particles`] got ready within `rect` (the
    /// scissor, physical pixels on the frame), in a pass on an alias at `origin`, or
    /// the frame.
    pub(crate) fn draw_particles_at(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        origin: Option<(u32, u32)>,
        size: (u32, u32),
        rect: [u32; 4],
    ) {
        let run = self.particle_run(rect);
        if self.particle_count > 0 && !run.is_empty() {
            pass.set_pipeline(&self.particles_pipeline);
            pass.set_bind_group(0, self.globals_at(origin, size), &[]);
            pass.set_bind_group(1, &self.particles_bind_group, &[]);
            pass.set_vertex_buffer(0, self.particle_ids.slice(..));
            pass.draw(0..6, run);
        }
    }

    /// Draw the backdrop [`Renderer::prepare_backdrop`] filled, `count` vertices,
    /// with the globals in `globals`.
    fn draw_backdrop_with(&self, pass: &mut wgpu::RenderPass<'_>, count: u32, globals: &wgpu::BindGroup) {
        if count == 0 {
            return;
        }
        if let Some((_, _, cache)) = &self.backdrop_cache.texture {
            pass.set_pipeline(&self.backdrop_cached_pipeline);
            pass.set_bind_group(0, globals, &[]);
            pass.set_bind_group(1, cache, &[]);
            pass.draw(0..3, 0..1);
        } else {
            pass.set_pipeline(if self.backdrop_grain {
                &self.backdrop_grain_pipeline
            } else {
                &self.backdrop_pipeline
            });
            pass.set_bind_group(0, globals, &[]);
            pass.set_vertex_buffer(0, self.backdrop_vertices.slice(..));
            pass.draw(0..count, 0..1);
        }
    }

    /// Draw `list` onto `target`, every layer in turn: [`Renderer::render`] when not
    /// buffered, and how a layer is drawn into its buffer when it is.
    ///
    /// `over` draws on top of what `target` holds, within `damage`: no clear and no
    /// background (the buffered compositor's frame, with a layer drawn straight onto
    /// it). Its layers are drawn whole, the first quad too.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
        over: bool,
    ) -> FrameStats {
        self.draw_to(device, queue, encoder, Target::Whole(target), size, scale, list, clear, damage, over)
    }

    /// [`Renderer::draw`] onto the whole target, or through aliases of parts of it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_to(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: Target<'_>,
        size: (u32, u32),
        scale: f32,
        list: &DrawList,
        clear: Rgba,
        damage: Option<&[Rect]>,
        over: bool,
    ) -> FrameStats {
        let (w, h) = size;
        // Through aliases, each is the damage, drawn whole.
        let alias_damage: Option<Vec<Rect>> = match target {
            Target::Aliases(a) => Some(a.iter().map(|x| alias::logical(x.rect, scale)).collect()),
            Target::Whole(_) => None,
        };
        let damage = alias_damage.as_deref().or(damage);
        // Groups with effects draw into textures first, each submitted, before any
        // of what they draw from is written for this draw.
        let fresh = std::mem::take(&mut self.fresh);
        self.prepare_groups(device, queue, &list.layers, scale, damage);
        // Scissor rectangles (physical pixels) for a partial frame.
        let scissors: Option<Vec<[u32; 4]>> = match target {
            Target::Aliases(a) => Some(a.iter().map(|x| x.rect).collect()),
            Target::Whole(_) => damage
                .filter(|_| !list.layers.is_empty())
                .map(|rects| rects.iter().filter_map(|r| scissor(*r, scale, size)).collect()),
        };
        let aliased = matches!(target, Target::Aliases(_));
        let (clear, backdrop_count, background) = if over {
            self.set_globals(queue, size);
            (clear, 0, false)
        } else {
            // An alias is cleared, as a whole frame is, so needs no backdrop for a flat
            // background.
            self.prepare_backdrop(device, queue, list, size, scale, clear, scissors.is_some() && !aliased)
        };
        if over {
            self.particle_count = 0;
        } else {
            self.prepare_particles(queue, list, size, scale);
        }
        // In a partial frame, a layer nowhere near the damage is neither prepared nor
        // drawn: each draw call costs, even where the scissor discards every pixel.
        // The first layer always draws, since it holds the background.
        let touches: Vec<Vec<bool>> = match (&scissors, damage) {
            (Some(_), Some(rects)) => list
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let bounds = layer_bounds(l);
                    rects
                        .iter()
                        .map(|r| i == 0 || bounds.is_some_and(|b| !b.intersect(r).is_empty()))
                        .collect()
                })
                .collect(),
            _ => vec![vec![true]; list.layers.len()],
        };
        let used: Vec<bool> = touches.iter().map(|t| t.iter().any(|&x| x)).collect();

        // What each quad shows of itself: walking from the frontmost quad back, the
        // pieces of it that no opaque quad drawn after it covers (see
        // crate::occlusion). Layers left undrawn have none.
        //
        // In a partial frame only the damage is drawn, so each piece is cut to it,
        // and a quad wholly outside it is neither drawn nor an occluder: what it
        // would hide is outside the damage too.
        let screen = Px { l: 0.0, t: 0.0, r: w as f32, b: h as f32 };
        let areas: Vec<Px> = match &scissors {
            Some(s) => {
                s.iter().map(|&[x, y, sw, sh]| Px::xywh([x as f32, y as f32, sw as f32, sh as f32])).collect()
            }
            None => vec![screen],
        };
        let hull = hull(&areas);
        let mut cover = Cover::default();
        let mut shown: Vec<Vec<Vec<Px>>> = vec![Vec::new(); list.layers.len()];
        // Likewise whether each text and image shows: a layer's are drawn over its
        // quads, so only the layers in front can hide them.
        let mut texts_shown: Vec<Vec<bool>> = vec![Vec::new(); list.layers.len()];
        let mut images_shown: Vec<Vec<bool>> = vec![Vec::new(); list.layers.len()];
        let mut paths_shown: Vec<Vec<bool>> = vec![Vec::new(); list.layers.len()];
        for (i, layer) in list.layers.iter().enumerate().rev() {
            if !used[i] {
                continue;
            }
            let shows =
                |r: Px| overlaps(&r, &areas) && !cut(cover.visible(r.intersect(&hull)), &areas).is_empty();
            // Where an item is drawn on the frame: through its layer's transform, if any.
            let drawn = |r: Rect| Px::xywh(phys(layer.transform.map_or(r, |t| t.bounds(r)), scale));
            texts_shown[i] = layer.texts.iter().map(|t| shows(drawn(text_bounds(t)))).collect();
            images_shown[i] = layer.images.iter().map(|m| shows(drawn(m.rect.intersect(&m.clip)))).collect();
            paths_shown[i] =
                layer.paths.iter().map(|p| shows(drawn(p.rect.expand(1.0).intersect(&p.clip)))).collect();
            let skip = usize::from(i == 0 && background);
            let quads = &layer.quads[skip..];
            let mut pieces = vec![Vec::new(); quads.len()];
            if let Some(t) = layer.transform {
                // Transformed quads are drawn whole, each within its own clip (in its
                // own space), and hide nothing: they aren't upright rectangles.
                for (k, q) in quads.iter().enumerate() {
                    let area = q.rect.expand(64.0).intersect(&q.clip);
                    if overlaps(&Px::xywh(phys(t.bounds(area), scale)), &areas) {
                        pieces[k] = vec![Px::xywh(phys(area, scale))];
                    }
                }
                shown[i] = pieces;
                continue;
            }
            for (k, q) in quads.iter().enumerate().rev() {
                let extent = occlusion::extent(q, scale, &hull);
                if !overlaps(&extent, &areas) {
                    continue;
                }
                pieces[k] = cut(cover.visible(extent), &areas);
                if self.occlude {
                    cover.add(q, scale, &hull);
                }
            }
            shown[i] = pieces;
        }

        // Quads for every layer go into three instance buffers, one for each pipeline,
        // a quad once per piece that shows, clipped to it. Each layer draws its runs,
        // in order, each from its pipeline's buffer.
        let mut plain: Vec<QuadInstance> = Vec::new();
        // Plain quad pieces drawn, however many parts each is split into.
        let mut plain_pieces = 0;
        let mut gradients: Vec<GradientInstance> = Vec::new();
        let mut borders: Vec<BorderInstance> = Vec::new();
        let mut ranges: Vec<Vec<(std::ops::Range<u32>, Pipe)>> = Vec::with_capacity(list.layers.len());
        for (i, layer) in list.layers.iter().enumerate() {
            let skip = usize::from(i == 0 && background);
            let mut runs: Vec<(std::ops::Range<u32>, Pipe)> = Vec::new();
            for (q, pieces) in layer.quads[skip..].iter().zip(&shown[i]) {
                enum Instance {
                    Plain(QuadInstance),
                    Gradient(GradientInstance),
                    Border(BorderInstance),
                }
                let border = q.border_gradient.as_ref().filter(|_| q.border_width > 0.0 && !q.is_shadow());
                // A gradient under a solid border goes to the border pipeline, which
                // can lay it out across the padding box and repeat it under the border.
                // It draws one radius, so corners of their own go to the gradient
                // pipeline, which lays the gradient across the whole box.
                let under = q
                    .gradient
                    .as_ref()
                    .filter(|_| q.border_width > 0.0 && !q.is_shadow() && q.corners.is_none());
                let instance = if let Some(border) = border {
                    Instance::Border(BorderInstance::of(q, border, scale))
                } else if let Some(g) = under {
                    Instance::Border(BorderInstance::tiled(q, g, scale))
                } else if q.gradient.is_some() || exact(q) || !self.plain_quads {
                    Instance::Gradient(GradientInstance::of(q, scale))
                } else {
                    Instance::Plain(QuadInstance::of(q, scale))
                };
                // A plain quad's piece is drawn as its part inside the fill, which the
                // shader colours without working anything out, and the rest round it.
                // So is a dashed border's box: its part inside as a plain quad's, its
                // border round it with fs_dashed, which then shades only that.
                let dashed_fill = match instance {
                    Instance::Gradient(quad)
                        if self.solid && layer.transform.is_none() && self.plain_quads =>
                    {
                        dashed_solid(&quad).map(|solid| (solid, QuadInstance::of(q, scale)))
                    }
                    _ => None,
                };
                let solid = match instance {
                    Instance::Plain(quad) if self.solid && layer.transform.is_none() => solid_part(&quad),
                    _ => dashed_fill.map(|(solid, _)| solid),
                };
                for p in pieces {
                    if matches!(instance, Instance::Plain(_)) {
                        plain_pieces += 1;
                    }
                    let parts = split_solid(p.to_xywh(), solid);
                    for &(clip, inside) in &parts {
                        let (at, pipe) = match instance {
                            Instance::Plain(quad) => {
                                let mut params = quad.params;
                                params[3] = if inside { 1.0 } else { 0.0 };
                                plain.push(QuadInstance { clip, params, ..quad });
                                (plain.len() as u32 - 1, Pipe::Plain)
                            }
                            Instance::Gradient(_) if inside => {
                                let Some((_, fill)) = dashed_fill else {
                                    unreachable!("only a dashed box has a part inside")
                                };
                                if fill.color[3] <= 0.0 {
                                    continue;
                                }
                                let mut params = fill.params;
                                params[3] = 1.0;
                                plain.push(QuadInstance { clip, params, ..fill });
                                (plain.len() as u32 - 1, Pipe::Plain)
                            }
                            Instance::Gradient(quad) => {
                                gradients.push(GradientInstance { clip, ..quad });
                                (gradients.len() as u32 - 1, gradient_pipe(&quad))
                            }
                            Instance::Border(quad) => {
                                borders.push(BorderInstance { clip, ..quad });
                                let full = full_kind(quad.params[2]) || full_kind(quad.params[3]);
                                let pipe = if full {
                                    Pipe::BorderFull
                                } else if quad.mode[0] == MODE_IMAGE {
                                    Pipe::BorderImage
                                } else {
                                    Pipe::Border
                                };
                                (borders.len() as u32 - 1, pipe)
                            }
                        };
                        match runs.last_mut() {
                            Some((run, last)) if *last == pipe && run.end == at => run.end = at + 1,
                            _ => runs.push((at..at + 1, pipe)),
                        }
                    }
                }
            }
            ranges.push(runs);
        }
        self.instances.write(device, queue, &plain);
        self.gradient_instances.write(device, queue, &gradients);
        self.border_instances.write(device, queue, &borders);

        // Images likewise: one instance each, drawn after each layer's quads.
        let mut image_instances = Vec::new();
        let mut image_ranges: Vec<Vec<(u32, String, bool)>> = Vec::with_capacity(list.layers.len());
        for (i, layer) in list.layers.iter().enumerate() {
            let mut drawn = Vec::new();
            for (j, item) in layer.images.iter().enumerate() {
                // Hidden, or outside the damage: kept for the next frame that draws it.
                if !images_shown[i].get(j).copied().unwrap_or(false) {
                    if let Some(gpu) = self.images.get_mut(&item.blob) {
                        gpu.used = true;
                    }
                    if let Some(spec) = &item.shader {
                        self.shaders.keep(spec);
                    }
                    if let Some(g) = &item.group {
                        self.groups.keep(&item.blob);
                        g.all_layers().for_each(|l| self.keep(l));
                    }
                    continue;
                }
                if let Some(g) = &item.group {
                    if let Some(s) = self.groups.shown(&item.blob) {
                        drawn.push((image_instances.len() as u32, item.blob.clone(), true));
                        image_instances.push(ImageInstance {
                            rect: s.rect,
                            params: [f32::from(u8::from(g.lens.is_some())), 0.0, 0.0, g.opacity],
                            clip: phys(item.clip, scale),
                            uv: s.uv,
                        });
                    }
                    continue;
                }
                if self.upload(device, queue, item, scale) {
                    let flip = if self.images[&item.blob].flip { 1.0 } else { 0.0 };
                    drawn.push((image_instances.len() as u32, item.blob.clone(), false));
                    image_instances.push(ImageInstance {
                        rect: phys(item.rect, scale),
                        params: [item.radius * scale, flip, f32::from(item.turn), 0.0],
                        clip: phys(item.clip, scale),
                        uv: [item.uv.x, item.uv.y, item.uv.w, item.uv.h],
                    });
                }
            }
            image_ranges.push(drawn);
        }
        if image_instances.len() > self.image_capacity {
            self.image_capacity = image_instances.len().next_power_of_two();
            self.image_instances = Self::image_buffer(device, self.image_capacity);
        }
        if !image_instances.is_empty() {
            gpu_work::write_buffer(queue, &self.image_instances, 0, bytemuck::cast_slice(&image_instances));
        }

        // Shape (or reuse) text, then prepare one text renderer per layer.
        self.viewport.update(queue, Resolution { width: w, height: h });
        self.viewport.set_weight(queue, self.text_weight);
        while self.text_renderers.len() < list.layers.len() {
            self.text_renderers.push(TextRenderer::new(
                &mut self.atlas,
                device,
                wgpu::MultisampleState::default(),
                None,
            ));
        }
        let mut text_count = 0;
        let (mut shape_time, mut glyph_time) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        // Large text's glyphs, drawn from their curves after each layer's other text.
        let mut glyphs: Vec<(usize, CurveGlyph)> = Vec::new();
        // Gradient text's paints; a text item's is its index plus one.
        let mut paints: Vec<PaintInstance> = Vec::new();
        for (i, layer) in list.layers.iter().enumerate() {
            if !used[i] {
                // Keep its shaped text cached for the next frame that draws it.
                for t in &layer.texts {
                    if let Some(c) = self.texts.get_mut(&(t.node, t.slot)) {
                        c.used = true;
                    }
                }
                continue;
            }
            // Only text that shows in the damage, and isn't hidden, is shaped and
            // prepared; the rest
            // keeps what it shaped for the next frame that draws it.
            let mut drawn: Vec<&TextItem> = Vec::with_capacity(layer.texts.len());
            let shaping = std::time::Instant::now();
            for (j, t) in layer.texts.iter().enumerate() {
                if texts_shown[i].get(j).copied().unwrap_or(false) {
                    self.shape(t);
                    drawn.push(t);
                } else if let Some(c) = self.texts.get_mut(&(t.node, t.slot)) {
                    c.used = true;
                }
            }
            text_count += drawn.len();
            shape_time += shaping.elapsed();
            // Inside a transform, all text is drawn from its curves (glyphon can only
            // draw upright text), within its clip in its own space.
            let transformed = layer.transform.is_some();
            let threshold = if transformed { 0.0 } else { self.curve_threshold };
            let overlay = self.curve_overlay;
            // Each one's paint: its gradient fill, if it has one (none to show the
            // overlay's tint).
            let paint_of: Vec<u32> = drawn
                .iter()
                .map(|t| match &t.fill {
                    Some(fill) if !overlay => {
                        paints.push(PaintInstance::of(fill, scale));
                        paints.len() as u32
                    }
                    _ => 0,
                })
                .collect();
            for (t, &paint) in drawn.iter().zip(&paint_of).filter(|(t, _)| curved(t, scale, threshold)) {
                let cached = &self.texts[&(t.node, t.slot)];
                let bounds = Px::xywh(phys(text_bounds(t), scale));
                let clip = if transformed { bounds } else { bounds.intersect(&hull) }.to_xywh();
                curve_glyphs(t, cached, scale, clip, transformed, paint, |g| glyphs.push((i, g)));
            }
            let text_areas = drawn.into_iter().zip(paint_of.iter().copied()).flat_map(|(t, paint)| {
                let clip = phys(text_bounds(t), scale);
                let cached = &self.texts[&(t.node, t.slot)];
                // Cut to the damage too, so glyphon lays out only the lines in it.
                let bounds = TextBounds {
                    left: (clip[0].floor() as i32).max(hull.l as i32),
                    top: (clip[1].floor() as i32).max(hull.t as i32),
                    right: ((clip[0] + clip[2]).ceil() as i32).min(hull.r as i32),
                    bottom: ((clip[1] + clip[3]).ceil() as i32).min(hull.b as i32),
                };
                let color = if overlay {
                    // Gradient text shows its tint too, though its colour is clear.
                    Color::rgba(30, 110, 255, if t.fill.is_some() { 255 } else { t.color.0[3] })
                } else {
                    Color::rgba(t.color.0[0], t.color.0[1], t.color.0[2], t.color.0[3])
                };
                // Large text is drawn from its curves; only its icon, if any, here.
                let curve = curved(t, scale, threshold);
                let text = (!curve).then(|| TextArea {
                    buffer: cached.paras.buffer(),
                    left: t.rect.x * scale,
                    top: (t.rect.y + cached.from) * scale,
                    scale,
                    bounds,
                    default_color: color,
                    custom_glyphs: &[],
                    paint,
                });
                let icon =
                    cached.icon.as_ref().filter(|_| !transformed).map(|(_, _, buffer, (x, top))| TextArea {
                        buffer,
                        left: (t.rect.x + x) * scale,
                        top: (t.rect.y + cached.from + top) * scale,
                        scale,
                        bounds,
                        default_color: color,
                        custom_glyphs: &[],
                        paint,
                    });
                text.into_iter().chain(icon)
            });
            let preparing = std::time::Instant::now();
            if let Err(e) = self.text_renderers[i].prepare(
                device,
                queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                text_areas,
                &mut self.swash_cache,
            ) {
                log::error!("text prepare failed: {e}");
            }
            glyph_time += preparing.elapsed();
        }
        // Paths that show, drawn by the same renderer as large text, before it:
        // each fill's outline, or its stroke's, expanded once and kept.
        type Shape<'a> = (usize, &'a crate::scene::PathItem, std::sync::Arc<crate::paths::Geometry>, u32);
        let mut paths: Vec<Shape> = Vec::new();
        for (i, layer) in list.layers.iter().enumerate() {
            for (j, p) in layer.paths.iter().enumerate() {
                if !paths_shown[i].get(j).copied().unwrap_or(false) {
                    continue;
                }
                let (shape, flags) = match &p.paint {
                    crate::scene::Paint::Fill { even_odd } => {
                        (Some(p.geometry.clone()), if *even_odd { 2 } else { 0 })
                    }
                    crate::scene::Paint::Stroke(s) => {
                        // A hairline is a device pixel wide, however it's zoomed.
                        let width = if s.width == 0.0 {
                            let stretch = layer.transform.map_or(1.0, |t| t.stretch().1);
                            crate::paths::hairline(p.scale * scale * stretch)
                        } else {
                            s.width
                        };
                        (crate::paths::stroked(&p.geometry, s, width), 0)
                    }
                    crate::scene::Paint::Spread { by, even_odd, .. } => {
                        (crate::paths::spread(&p.geometry, *even_odd, *by), 0)
                    }
                };
                if let Some(shape) = shape
                    && let Some(outline) = &shape.outline
                {
                    self.curves.add_path(shape.key, outline);
                    paths.push((i, p, shape, flags));
                }
            }
        }
        for (_, g) in &glyphs {
            if let (crate::curves::CurveKey::Path(key), Some((glyph, shape))) = (g.key, &g.shape) {
                self.curves.add_shaped_glyph(&mut self.font_system, key, *glyph, shape);
            }
        }
        // Every curve glyph's and path's outline in the textures, then their
        // instances, by layer: each layer's paths, then its glyphs.
        let path_keys = paths.iter().map(|(_, _, g, _)| crate::curves::CurveKey::Path(g.key));
        self.curves.prepare(
            device,
            queue,
            &mut self.font_system,
            path_keys.chain(glyphs.iter().map(|(_, g)| g.key)),
        );
        let xfs: Vec<Option<Affine>> =
            list.layers.iter().map(|l| l.transform.map(|t| t.physical(scale))).collect();
        // Those drawn the same way before are copied from where they were kept.
        let mut kept = StillRuns { size, ..StillRuns::default() };
        let mut path_runs: Vec<Vec<CurveRun>> = vec![Vec::new(); list.layers.len()];
        let mut curve_runs: Vec<Vec<CurveRun>> = vec![Vec::new(); list.layers.len()];
        let flags = u32::from(self.curve_overlay);
        for (i, p, g, path_flags) in &paths {
            let key = crate::curves::CurveKey::Path(g.key);
            let Some(placed) = self.curves.placed(&key) else {
                continue;
            };
            let paint = p.gradient.as_ref().map_or(0, |g| {
                paints.push(PaintInstance::of_path(g, p, scale));
                paints.len() as u32
            });
            let transformed = list.layers[*i].transform.is_some();
            let area = Px::xywh(phys(p.rect.expand(1.0).intersect(&p.clip), scale));
            let clip = if transformed { area } else { area.intersect(&hull) }.to_xywh();
            let instance = crate::curves::CurveInstance {
                origin: [
                    (p.origin.0 + g.at.0 * p.scale) * scale,
                    (p.origin.1 + g.at.1 * p.scale) * scale,
                    g.unit * p.scale * scale,
                    // A shadow's blur, in its outline's units.
                    match p.paint {
                        crate::scene::Paint::Spread { blur, .. } => blur / g.unit,
                        _ => 0.0,
                    },
                ],
                xform: crate::curves::CurveInstance::IDENTITY,
                bbox: placed.bbox,
                color: p.color.to_linear(),
                clip,
                glyph: [placed.bands, placed.n, *path_flags, paint],
            };
            kept.add(
                &mut self.stills,
                key,
                instance,
                (*i, xfs[*i].as_ref(), list.layers[*i].zooming),
                &paints,
                &mut path_runs[*i],
            );
        }
        for (i, g) in &glyphs {
            let Some(p) = self.curves.placed(&g.key) else { continue };
            let boost = if g.paint == 0 { crate::curves::boost(g.color, self.text_weight) } else { 0.0 };
            let flags = flags | ((boost * 1024.0).round() as u32) << 8;
            let instance = crate::curves::CurveInstance {
                origin: [g.origin[0], g.origin[1], g.size, g.blur],
                xform: crate::curves::CurveInstance::IDENTITY,
                bbox: p.bbox,
                color: g.color,
                clip: g.clip,
                glyph: [p.bands, p.n, flags, g.paint],
            };
            kept.add(
                &mut self.stills,
                g.key,
                instance,
                (*i, xfs[*i].as_ref(), list.layers[*i].zooming),
                &paints,
                &mut curve_runs[*i],
            );
        }
        let StillRuns { curves: mut curve_instances, stills, scaled, records, .. } = kept;
        let first_record = curve_instances.len() as u32;
        curve_instances.extend(records.iter().map(|(_, r)| r.instance));
        self.stills.write(device, queue, &stills, &scaled);
        self.curves.write_instances(device, queue, &curve_instances);
        self.paints.write(device, queue, &mut self.viewport, &paints);

        // The whole frame once, or every layer once per damaged rectangle; and in
        // each, the backdrop only where no opaque quad covers it.
        let partial = scissors.is_some();
        let passes = scissors.unwrap_or_else(|| vec![[0, 0, w, h]]);
        let backdrops: Vec<Vec<Px>> = passes
            .iter()
            .map(|&[sx, sy, sw, sh]| {
                if backdrop_count == 0 && self.particle_count == 0 {
                    return Vec::new();
                }
                cover.visible(Px { l: sx as f32, t: sy as f32, r: (sx + sw) as f32, b: (sy + sh) as f32 })
            })
            .collect();
        let shaded = shaded(&passes, &backdrops, &shown, &touches);
        // Snow is drawn in each backdrop piece (see below): only the flakes in it.
        let pieces: Vec<[u32; 4]> = backdrops.iter().flatten().map(|p| piece_scissor(*p)).collect();
        let flakes = self.place_particles(device, queue, &pieces);
        if let Target::Aliases(a) = target {
            self.prepare_alias_globals(device, queue, size, a);
        }
        // Transformed layers draw through globals of their own, on every target.
        let origins: Vec<Option<(u32, u32)>> = match target {
            Target::Whole(_) => vec![None],
            Target::Aliases(a) => a.iter().map(|x| Some((x.rect[0], x.rect[1]))).collect(),
        };
        for (i, xf) in xfs.iter().enumerate() {
            if let Some(xf) = xf.filter(|_| used[i]) {
                for &o in &origins {
                    self.prepare_xf_globals(device, queue, o, size, &xf);
                }
            }
        }

        // Curves to keep, each drawn as it would be on the frame, moved to its cell.
        if !records.is_empty() {
            let side = (self.stills.side(), self.stills.side());
            let moved = |(i, r): &(usize, crate::stills::Record)| {
                r.off_frame.then(|| {
                    let to = Affine::translate(r.frame_at[0], r.frame_at[1]);
                    xfs[*i].unwrap_or(Affine::IDENTITY).then(&to)
                })
            };
            let moved: Vec<Option<Affine>> = records.iter().map(moved).collect();
            for xf in moved.iter().flatten() {
                self.prepare_xf_globals(device, queue, None, side, xf);
            }
            let (view, fresh) = self.stills.atlas(device);
            let load = if fresh { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("still curves"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (n, (i, r)) in records.iter().enumerate() {
                let [x, y, cw, ch] = r.cell;
                let globals = if let Some(xf) = &moved[n] {
                    pass.set_viewport(0.0, 0.0, side.0 as f32, side.1 as f32, 0.0, 1.0);
                    self.globals_through(None, side, Some(xf))
                } else {
                    pass.set_viewport(r.frame_at[0], r.frame_at[1], w as f32, h as f32, 0.0, 1.0);
                    self.globals_through(origins[0], size, xfs[*i].as_ref())
                };
                pass.set_scissor_rect(x, y, cw, ch);
                let at = first_record + n as u32;
                self.curves.draw(&mut pass, globals, &self.paints.curves, at..at + 1);
            }
        }

        let [r, g, b, a] = clear.to_linear();
        // A render pass per target: the whole frame's, drawing every rectangle; or
        // each alias's, drawing its own, at its origin on the frame.
        type Pass<'v> = (&'v wgpu::TextureView, Option<(u32, u32)>, std::ops::Range<usize>);
        let targets: Vec<Pass> = match target {
            Target::Whole(view) => vec![(view, None, 0..passes.len())],
            Target::Aliases(a) => {
                a.iter().enumerate().map(|(n, x)| (x.view, Some((x.rect[0], x.rect[1])), n..n + 1)).collect()
            }
        };
        for (view, origin, rects) in targets {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // An alias is drawn whole, but over what another pass drew.
                        load: if (over && !fresh) || (partial && !aliased) {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color {
                                r: r as f64,
                                g: g as f64,
                                b: b as f64,
                                a: a as f64,
                            })
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // An alias sees the frame through a viewport the frame's size, moved so
            // its origin is the alias's corner: everything drawn, text too, lands
            // where it would on the frame. Scissors are the alias's own pixels.
            let (ox, oy) = origin.unwrap_or((0, 0));
            let globals = self.globals_at(origin, size);
            if origin.is_some() {
                pass.set_viewport(-(ox as f32), -(oy as f32), w as f32, h as f32, 0.0, 1.0);
            }
            for n in rects {
                let [sx, sy, sw, sh] = passes[n];
                for p in &backdrops[n] {
                    let [l, t, pw, ph] = piece_scissor(*p);
                    pass.set_scissor_rect(l - ox, t - oy, pw, ph);
                    self.draw_backdrop_with(&mut pass, backdrop_count, globals);
                    // Snow over it, where it shows: none under opaque windows.
                    self.draw_particles_at(&mut pass, origin, size, [l, t, pw, ph]);
                }
                pass.set_scissor_rect(sx - ox, sy - oy, sw, sh);
                for (i, runs) in ranges.iter().enumerate() {
                    if !touches[i].get(n).copied().unwrap_or(true) {
                        continue;
                    }
                    let globals = self.globals_through(origin, size, xfs[i].as_ref());
                    for (run, pipe) in runs {
                        // glyphon binds its own pipeline, bind group and vertex buffer
                        // when it draws a layer's text, so rebind ours for every layer.
                        let (pipeline, instances) = match pipe {
                            Pipe::Plain => (&self.plain_pipeline, &self.instances),
                            Pipe::Gradient => (&self.pipeline, &self.gradient_instances),
                            Pipe::GradientFull => (&self.full_pipeline, &self.gradient_instances),
                            Pipe::Exact => (&self.exact_pipeline, &self.gradient_instances),
                            Pipe::Dashed => (&self.dashed_pipeline, &self.gradient_instances),
                            Pipe::DashedRound => (&self.dashed_round_pipeline, &self.gradient_instances),
                            Pipe::Border => (&self.border_pipeline, &self.border_instances),
                            Pipe::BorderImage => (&self.border_image_pipeline, &self.border_instances),
                            Pipe::BorderFull => (&self.border_full_pipeline, &self.border_instances),
                        };
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, globals, &[]);
                        pass.set_vertex_buffer(0, instances.buffer.slice(..));
                        if let Some((_, group)) = &instances.storage {
                            pass.set_bind_group(1, group, &[]);
                        }
                        pass.draw(0..4, run.clone());
                    }
                    if !image_ranges[i].is_empty() {
                        pass.set_bind_group(0, globals, &[]);
                        pass.set_vertex_buffer(0, self.image_instances.slice(..));
                        let mut bound = None;
                        for (at, blob, group) in &image_ranges[i] {
                            if bound != Some(*group) {
                                let grouped = self.groups.pipeline().filter(|_| *group);
                                pass.set_pipeline(grouped.unwrap_or(&self.image_pipeline));
                                bound = Some(*group);
                            }
                            let texture = match group {
                                true => self.groups.bind_group(blob).expect("shown"),
                                false => &self.images[blob].bind_group,
                            };
                            pass.set_bind_group(1, texture, &[]);
                            pass.draw(0..4, *at..*at + 1);
                        }
                    }
                    let upright = self.globals_at(origin, size);
                    self.draw_curves(&mut pass, globals, upright, &path_runs[i]);
                    if let Err(e) = self.text_renderers[i].render(&self.atlas, &self.viewport, &mut pass) {
                        log::error!("text render failed: {e}");
                    }
                    self.draw_curves(&mut pass, globals, upright, &curve_runs[i]);
                }
            }
        }

        FrameStats {
            quads: plain_pieces + gradients.len(),
            texts: text_count,
            layers: list.layers.len(),
            cached: 0,
            shaded,
            flakes,
            pipes: [plain_pieces, gradients.len(), borders.len()],
            scratched: 0,
            shape: shape_time,
            glyphs: glyph_time,
            curves: curve_instances.len(),
            stills: stills.len() + scaled.len(),
            soft: self.stills.soft(),
        }
    }

    fn draw_curves(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        globals: &wgpu::BindGroup,
        upright: &wgpu::BindGroup,
        runs: &[CurveRun],
    ) {
        for run in runs {
            match run {
                CurveRun::Curves(r) => self.curves.draw(pass, globals, &self.paints.curves, r.clone()),
                CurveRun::Stills(r) => self.stills.draw(pass, upright, r.clone(), crate::stills::From::Exact),
                CurveRun::Scaled(r, from) => self.stills.draw(pass, upright, r.clone(), *from),
            }
        }
    }

    /// Shaping is the expensive part of text, so each text item keeps its
    /// paragraphs: a changed string reshapes only the paragraphs that changed, a
    /// new size, width, font or alignment all of them. Then only what shows is
    /// laid out. Shaping is in logical pixels; glyphon applies the display scale
    /// at prepare time.
    fn shape(&mut self, t: &TextItem) {
        let width = (t.rect.w > 0.0).then_some(t.rect.w);
        let align = match t.align {
            crate::scene::Align::Left => None,
            crate::scene::Align::Center => Some(glyphon::cosmic_text::Align::Center),
            crate::scene::Align::Right => Some(glyphon::cosmic_text::Align::Right),
            crate::scene::Align::FlushLeft => Some(glyphon::cosmic_text::Align::Left),
            crate::scene::Align::Justified => Some(glyphon::cosmic_text::Align::Justified),
        };
        let fonts = &mut self.font_system;
        let fresh = |fonts: &mut FontSystem| CachedText {
            paras: if t.icon.is_some() || t.truncate {
                Paragraphs::label(fonts, t.icon, &t.text, &t.font, width, align, t.truncate)
            } else if let Some(runs) = &t.runs {
                Paragraphs::rich(fonts, &t.text, &t.font, width, align, runs.clone())
            } else {
                Paragraphs::styled(fonts, &t.text, &t.font, width, align, t.highlight)
            },
            icon: None,
            from: 0.0,
            used: true,
        };
        let cached = match self.texts.entry((t.node, t.slot)) {
            Entry::Occupied(e)
                if e.get().paras.fits(&t.font, align, t.highlight.as_ref(), t.runs.as_ref())
                    && e.get().paras.is_label(t.icon, t.truncate) =>
            {
                let c = e.into_mut();
                c.paras.set_font_size(t.font.size);
                c.paras.set_width(width);
                c.paras.set_text(fonts, &t.text);
                c
            }
            Entry::Occupied(mut e) => {
                e.insert(fresh(fonts));
                e.into_mut()
            }
            Entry::Vacant(e) => e.insert(fresh(fonts)),
        };
        cached.used = true;
        let shown = text_bounds(t);
        cached.from = (shown.y - t.rect.y).max(0.0);
        cached.paras.show(fonts, cached.from, shown.h.max(0.0));
        // The icon, drawn apart from the text where the text left room for it.
        cached.icon = match (t.icon, cached.paras.icon_x(), cached.icon.take()) {
            (Some(c), Some(at), Some((was, size, buffer, _))) if was == c && size == t.font.size => {
                Some((c, size, buffer, at))
            }
            (Some(c), Some(at), _) => {
                Some((c, t.font.size, crate::fonts::icon_buffer(fonts, c, t.font.size), at))
            }
            _ => None,
        };
    }
}

/// Physical pixels the quad and backdrop shaders run on in a frame drawn in
/// scissors `passes`: the `backdrops` pieces of each, and each layer's quads'
/// pieces (`shown`) in the passes the layer `touches`.
/// A backdrop piece's scissor (physical pixels, x, y, w, h): pieces are in whole
/// pixels, within the target and their rectangle.
fn piece_scissor(p: Px) -> [u32; 4] {
    let (l, t) = (p.l.max(0.0) as u32, p.t.max(0.0) as u32);
    [l, t, p.r as u32 - l, p.b as u32 - t]
}

fn shaded(passes: &[[u32; 4]], backdrops: &[Vec<Px>], shown: &[Vec<Vec<Px>>], touches: &[Vec<bool>]) -> u64 {
    let mut total = 0.0;
    for (n, &[sx, sy, sw, sh]) in passes.iter().enumerate() {
        let area = Px { l: sx as f32, t: sy as f32, r: (sx + sw) as f32, b: (sy + sh) as f32 };
        total += backdrops[n].iter().map(Px::area).sum::<f64>();
        for (i, quads) in shown.iter().enumerate() {
            if touches[i].get(n).copied().unwrap_or(true) {
                total += quads.iter().flatten().map(|p| p.intersect(&area).area()).sum::<f64>();
            }
        }
    }
    total as u64
}

/// A video dma-buf's planes imported as the renderer imports them, to convert by
/// hand: for checking a device's import path off the desktop (decode-probe's
/// `--gpu`). The renderer itself keeps its imports and targets ([`Renderer::upload`]).
pub struct ImportedVideo {
    luma: wgpu::TextureView,
    chroma: wgpu::TextureView,
    colour: protocol::surface::Colour,
    ten: bool,
}

impl ImportedVideo {
    /// Import NV12 (or P010) dma-buf `buffer`'s planes. Fails as the renderer would.
    pub fn import(
        device: &wgpu::Device,
        buffer: &crate::surface::SharedBuffer,
    ) -> Result<ImportedVideo, String> {
        match shared_planes(device, buffer)? {
            Planes::Nv12 { luma, chroma, colour, ten } => Ok(ImportedVideo { luma, chroma, colour, ten }),
            Planes::Rgba(_) | Planes::Columns(..) => Err("not NV12 in rows".into()),
        }
    }

    /// Convert the frame into `target` (see [`crate::yuv::Nv12Converter::target`]).
    pub fn convert(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        converter: &mut crate::yuv::Nv12Converter,
        target: &wgpu::TextureView,
    ) {
        converter.convert(device, queue, &self.luma, &self.chroma, (self.colour, self.ten), target);
    }
}

/// Dma-buf `buffer`'s planes as textures to sample, in place: imported into the
/// GPU's Vulkan driver, which reads the memory the service drew into. Linux and
/// Vulkan only; the desktop offers dma-bufs only where the device can import them.
pub(crate) fn shared_planes(
    device: &wgpu::Device,
    buffer: &crate::surface::SharedBuffer,
) -> Result<Planes, String> {
    use crate::surface::SharedFormat;
    use protocol::surface::{COLUMN, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_Y_TILED};
    use wgpu::TextureFormat as F;
    let rows = DRM_FORMAT_MOD_LINEAR;
    let (w, h) = (buffer.width, buffer.height);
    Ok(match buffer.format {
        // The same format image uploads use, so a frame looks the same either way.
        SharedFormat::Rgba => {
            Planes::Rgba(import_plane(device, buffer, F::Rgba8UnormSrgb, rows, w, h, buffer.offset)?)
        }
        SharedFormat::Nv12 { chroma_offset, colour, tiled, ten } => {
            let modifier = if tiled { DRM_FORMAT_MOD_Y_TILED } else { rows };
            let (one, two) = if ten { (F::R16Unorm, F::Rg16Unorm) } else { (F::R8Unorm, F::Rg8Unorm) };
            Planes::Nv12 {
                luma: import_plane(device, buffer, one, modifier, w, h, buffer.offset)?,
                chroma: import_plane(device, buffer, two, modifier, w / 2, h / 2, chroma_offset)?,
                colour,
                ten,
            }
        }
        SharedFormat::Columns(c) => {
            // Three 10-bit samples to a texel, or an 8-bit one (and a Cb and Cr).
            let (luma, chroma) =
                if c.ten { (F::Rgb10a2Unorm, F::Rgb10a2Unorm) } else { (F::R8Unorm, F::Rg8Unorm) };
            let (lw, cw) = if c.ten { (COLUMN / 4, COLUMN / 4) } else { (COLUMN, COLUMN / 2) };
            let column = |n| {
                Ok(crate::yuv::Column {
                    luma: import_plane(device, buffer, luma, rows, lw, h, c.start(n))?,
                    chroma: import_plane(
                        device,
                        buffer,
                        chroma,
                        rows,
                        cw,
                        h / 2,
                        c.start(n) + c.chroma_offset,
                    )?,
                })
            };
            Planes::Columns((0..c.count(w)).map(column).collect::<Result<_, String>>()?, c)
        }
    })
}

/// One plane of dma-buf `buffer`: `width` x `height` texels of `format` from
/// `offset`, `buffer.stride` bytes a row, laid out as the DRM `modifier` says.
///
/// For a frame in columns that's linear, not the buffer's own modifier: that says how the
/// columns are arranged, and within one rows simply follow each other. Mesa's driver for
/// the Pi takes any modifier but linear for its own tiling, so others are only given to a
/// driver that says it knows them.
#[cfg(target_os = "linux")]
fn import_plane(
    device: &wgpu::Device,
    buffer: &crate::surface::SharedBuffer,
    format: wgpu::TextureFormat,
    modifier: u64,
    width: u32,
    height: u32,
    offset: u32,
) -> Result<wgpu::TextureView, String> {
    use wgpu::hal;
    if !device.features().contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF) {
        return Err("the GPU's driver can't import dma-bufs".into());
    }
    if !device.features().contains(format.required_features()) {
        return Err(format!("the GPU can't sample {format:?}"));
    }
    let fd = buffer.fd.try_clone().map_err(|e| format!("its descriptor: {e}"))?;
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let hal_desc = hal::TextureDescriptor {
        label: Some("surface"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUses::RESOURCE,
        memory_flags: hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    // SAFETY: the device has VULKAN_EXTERNAL_MEMORY_DMA_BUF (checked above), and the
    // surface checked the buffer: rows `stride` bytes apart (of the whole picture, or
    // of a column), big enough for every plane at its offset.
    let hal_texture = unsafe {
        let device = device.as_hal::<hal::api::Vulkan>().ok_or("not a Vulkan device")?;
        if modifier != protocol::surface::DRM_FORMAT_MOD_LINEAR && !samples(&device, format, modifier) {
            return Err(format!("the GPU can't read {format:?} with modifier {modifier:#x}"));
        }
        device.texture_from_dmabuf_fd(fd, &hal_desc, modifier, u64::from(buffer.stride), u64::from(offset))
    }
    .map_err(|e| format!("import a {width}x{height} {format:?} dma-buf plane: {e}"))?;
    let desc = wgpu::TextureDescriptor {
        label: Some("surface"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    // SAFETY: `hal_texture` came from this device and matches `desc`. Its contents
    // are the service's finished frame, defined before the part saying so was sent.
    let texture = unsafe {
        device.create_texture_from_hal::<hal::api::Vulkan>(
            hal_texture,
            &desc,
            wgpu::TextureUses::UNINITIALIZED,
        )
    };
    Ok(texture.create_view(&wgpu::TextureViewDescriptor::default()))
}

/// Whether `device` samples images of `format` laid out as the DRM `modifier` says, in
/// one plane of memory. Only the formats of a video's planes are known here.
#[cfg(target_os = "linux")]
fn samples(device: &wgpu::hal::vulkan::Device, format: wgpu::TextureFormat, modifier: u64) -> bool {
    use ash::vk;
    let format = match format {
        wgpu::TextureFormat::R8Unorm => vk::Format::R8_UNORM,
        wgpu::TextureFormat::Rg8Unorm => vk::Format::R8G8_UNORM,
        wgpu::TextureFormat::R16Unorm => vk::Format::R16_UNORM,
        wgpu::TextureFormat::Rg16Unorm => vk::Format::R16G16_UNORM,
        _ => return false,
    };
    let instance = device.shared_instance().raw_instance();
    let ask = |list: &mut vk::DrmFormatModifierPropertiesListEXT| {
        let mut out = vk::FormatProperties2::default().push_next(list);
        // SAFETY: the device's own physical device, and structures alive for the call.
        // The list has room for as many as it says.
        unsafe {
            instance.get_physical_device_format_properties2(device.raw_physical_device(), format, &mut out);
        }
    };
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    ask(&mut list);
    let mut known =
        vec![vk::DrmFormatModifierPropertiesEXT::default(); list.drm_format_modifier_count as usize];
    let mut list =
        vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut known);
    ask(&mut list);
    known.iter().any(|m| {
        m.drm_format_modifier == modifier
            && m.drm_format_modifier_plane_count == 1
            && m.drm_format_modifier_tiling_features.contains(vk::FormatFeatureFlags::SAMPLED_IMAGE)
    })
}

#[cfg(not(target_os = "linux"))]
fn import_plane(
    _device: &wgpu::Device,
    _buffer: &crate::surface::SharedBuffer,
    _format: wgpu::TextureFormat,
    _modifier: u64,
    _width: u32,
    _height: u32,
    _offset: u32,
) -> Result<wgpu::TextureView, String> {
    Err("dma-bufs are Linux only".into())
}

/// Where text item `t` may draw: its rect within its clip. A zero width means
/// the text doesn't wrap (a single-line field), so then only the clip bounds it
/// across.
/// Whether a text item is drawn from its glyphs' curves: at `threshold`
/// physical pixels and above ([`crate::curves::THRESHOLD`] unless comparing).
fn curved(t: &TextItem, scale: f32, threshold: f32) -> bool {
    // Rich text all one way or the other, by its largest run. Stroked text is
    // always drawn from its curves (glyphon draws no strokes), and so is text
    // with outlines or a shadow.
    t.stroke.is_some()
        || t.effects.is_some()
        || crate::rich::largest(&t.font, t.runs.as_ref()) * scale >= threshold
}

/// Some of a layer's curves, in the order they're drawn: instances of one kind.
#[derive(Debug, Clone, PartialEq)]
enum CurveRun {
    /// Drawn by the curve shader.
    Curves(std::ops::Range<u32>),
    /// Copied from where they're kept ([`crate::stills`]).
    Stills(std::ops::Range<u32>),
    /// The same, at another size.
    Scaled(std::ops::Range<u32>, crate::stills::From),
}

/// A frame's curves, as each is to be drawn.
#[derive(Default)]
struct StillRuns {
    size: (u32, u32),
    curves: Vec<crate::curves::CurveInstance>,
    stills: Vec<crate::stills::Still>,
    scaled: Vec<crate::stills::Scaled>,
    /// Those to keep this frame, and the layer of each.
    records: Vec<(usize, crate::stills::Record)>,
}

impl StillRuns {
    /// Add `instance` of `key`, of layer `i` through `xf` (and whether that's a
    /// canvas's being zoomed), to the layer's `runs`.
    fn add(
        &mut self,
        kept: &mut crate::stills::Stills,
        key: crate::curves::CurveKey,
        instance: crate::curves::CurveInstance,
        (i, xf, zooming): (usize, Option<&Affine>, u32),
        paints: &[PaintInstance],
        runs: &mut Vec<CurveRun>,
    ) {
        use crate::stills::How;
        let paint = match instance.glyph[3] {
            0 => 0,
            n => paints[n as usize - 1].look(instance.origin),
        };
        // The overlay shows what's drawn by curves, still or not.
        let how = match instance.glyph[2] & 1 {
            0 => kept.how(key, &instance, xf, self.size, paint, zooming),
            _ => How::Curves,
        };
        let still = match how {
            How::Hidden => return,
            How::Curves => {
                let at = self.curves.len() as u32;
                self.curves.push(instance);
                match runs.last_mut() {
                    Some(CurveRun::Curves(r)) if r.end == at => r.end += 1,
                    _ => runs.push(CurveRun::Curves(at..at + 1)),
                }
                return;
            }
            How::Scaled(scaled, from) => {
                let at = self.scaled.len() as u32;
                self.scaled.push(scaled);
                match runs.last_mut() {
                    Some(CurveRun::Scaled(r, f)) if r.end == at && *f == from => r.end += 1,
                    _ => runs.push(CurveRun::Scaled(at..at + 1, from)),
                }
                return;
            }
            How::Still(still) => still,
            How::Record(still, record) => {
                self.records.push((i, record));
                still
            }
        };
        let at = self.stills.len() as u32;
        self.stills.push(still);
        match runs.last_mut() {
            Some(CurveRun::Stills(r)) if r.end == at => r.end += 1,
            _ => runs.push(CurveRun::Stills(at..at + 1)),
        }
    }
}

/// A glyph of large text to draw from its curves.
struct CurveGlyph {
    key: crate::curves::CurveKey,
    /// For a glyph stroked or grown: the glyph and the shape (`key` is a
    /// path's, a hash of the two).
    shape: Option<(crate::curves::GlyphKey, crate::curves::GlyphShape)>,
    /// A shadow's blur, in ems.
    blur: f32,
    /// Its pen position on the baseline, and its size, in physical pixels.
    origin: [f32; 2],
    size: f32,
    /// Linear, straight alpha.
    color: [f32; 4],
    clip: [f32; 4],
    /// Its paint plus one, or 0 (see paint.wgsl): a gradient fill's, its fill
    /// pass only.
    paint: u32,
}

/// Each laid out glyph of a text item, placed as glyphon would place it (but
/// not snapped to whole pixels, so moving or zooming text glides).
fn curve_glyphs(
    t: &TextItem,
    cached: &CachedText,
    scale: f32,
    clip: [f32; 4],
    with_icon: bool,
    paint: u32,
    mut out: impl FnMut(CurveGlyph),
) {
    let left = t.rect.x * scale;
    let top = (t.rect.y + cached.from) * scale;
    // A label's icon too, where glyphon won't draw it (inside a transform).
    let icon = cached
        .icon
        .as_ref()
        .filter(|_| with_icon)
        .map(|(_, _, buffer, (x, y))| (buffer, left + x * scale, top + y * scale));
    // Its shadow, its outlines outermost first, the glyphs, then (over them
    // all) their strokes: each pass over every glyph, so one glyph's outline
    // never covers the next one's fill.
    enum Pass {
        Spread { color: Rgba, by: f32, blur: f32, at: (f32, f32) },
        Fill,
        Stroke,
    }
    let fx = t.effects.as_deref();
    // Outlines go round a stroke's outer edge.
    let from = t.stroke.as_ref().map_or(0.0, |(_, s)| s.width / 2.0);
    let mut passes: Vec<Pass> = Vec::new();
    if let Some(fx) = fx {
        // The last listed lowest.
        for h in fx.shadows.iter().rev() {
            let by = fx.spread() + h.spread + from;
            passes.push(Pass::Spread { color: h.color, by, blur: h.blur, at: (h.dx * scale, h.dy * scale) });
        }
        for &(color, by) in fx.outlines.iter().rev() {
            passes.push(Pass::Spread { color, by: by + from, blur: 0.0, at: (0.0, 0.0) });
        }
    }
    passes.push(Pass::Fill);
    if t.stroke.is_some() {
        passes.push(Pass::Stroke);
    }
    for pass in &passes {
        for (buffer, left, top) in std::iter::once((cached.paras.buffer(), left, top)).chain(icon) {
            for run in buffer.layout_runs() {
                for g in run.glyphs {
                    let glyph = crate::curves::GlyphKey {
                        font: g.font_id,
                        glyph: g.glyph_id,
                        weight: g.font_weight.0,
                        fake_italic: g
                            .cache_key_flags
                            .contains(glyphon::cosmic_text::CacheKeyFlags::FAKE_ITALIC),
                    };
                    let shaped = |shape: crate::curves::GlyphShape| {
                        let key = crate::curves::CurveKey::Path(shape.key(glyph));
                        (key, Some((glyph, shape)))
                    };
                    // Its gradient fills the glyphs only, not their outlines,
                    // shadow or stroke.
                    let filled = matches!(pass, Pass::Fill) && paint != 0;
                    let ((key, shape), color, blur, at) = match (pass, &t.stroke) {
                        (Pass::Stroke, Some((ink, style))) => {
                            let width = style.width / g.font_size;
                            (
                                shaped(crate::curves::GlyphShape::Stroke(style.clone(), width)),
                                *ink,
                                0.0,
                                (0.0, 0.0),
                            )
                        }
                        (Pass::Spread { color, by, blur, at }, _) => {
                            let shape = if *by > 0.0 {
                                shaped(crate::curves::GlyphShape::Spread(by / g.font_size))
                            } else {
                                (crate::curves::CurveKey::Glyph(glyph), None)
                            };
                            (shape, *color, blur / g.font_size, *at)
                        }
                        _ => {
                            let color = g.color_opt.map_or(t.color, |c| Rgba([c.r(), c.g(), c.b(), c.a()]));
                            ((crate::curves::CurveKey::Glyph(glyph), None), color, 0.0, (0.0, 0.0))
                        }
                    };
                    // Outlined text with no fill: only its strokes.
                    if color.0[3] == 0 && !filled {
                        continue;
                    }
                    out(CurveGlyph {
                        key,
                        shape,
                        blur,
                        origin: [
                            left + at.0 + (g.x + g.font_size * g.x_offset) * scale,
                            top + at.1 + (run.line_y + g.y - g.font_size * g.y_offset) * scale,
                        ],
                        size: g.font_size * scale,
                        color: color.to_linear(),
                        clip,
                        paint: if filled { paint } else { 0 },
                    });
                }
            }
        }
    }
}

pub(crate) use crate::scene::{layer_bounds, text_bounds};

/// A rectangle of the frame (physical pixels) and a render target holding just it:
/// an alias of the scanout buffer, see [`crate::alias`].
pub struct Alias<'a> {
    pub rect: PxRect,
    pub view: &'a wgpu::TextureView,
}

/// Whether `r` overlaps any of `areas`.
fn overlaps(r: &Px, areas: &[Px]) -> bool {
    !r.is_empty() && areas.iter().any(|a| !r.intersect(a).is_empty())
}

/// `pieces` cut to `areas`: each piece's part in each area it overlaps.
fn cut(pieces: Vec<Px>, areas: &[Px]) -> Vec<Px> {
    if let [one] = areas {
        return pieces.iter().map(|p| p.intersect(one)).filter(|p| !p.is_empty()).collect();
    }
    pieces.iter().flat_map(|p| areas.iter().map(|a| p.intersect(a))).filter(|p| !p.is_empty()).collect()
}

/// The smallest rectangle holding all of `areas` (empty for none).
fn hull(areas: &[Px]) -> Px {
    areas
        .iter()
        .copied()
        .reduce(|a, b| Px { l: a.l.min(b.l), t: a.t.min(b.t), r: a.r.max(b.r), b: a.b.max(b.b) })
        .unwrap_or(Px { l: 0.0, t: 0.0, r: 0.0, b: 0.0 })
}

/// An alias's origin on the frame and the frame's size, physical pixels.
type AliasKey = ((u32, u32), (u32, u32));
/// A transformed layer's globals: the target's origin on the frame (an alias's), its
/// size, and the transform's bits.
type XfKey = (Option<(u32, u32)>, (u32, u32), [u32; 6]);

/// Where [`Renderer::draw`] draws.
#[derive(Clone, Copy)]
pub(crate) enum Target<'a> {
    Whole(&'a wgpu::TextureView),
    Aliases(&'a [Alias<'a>]),
}

/// A damage rectangle (logical) as a scissor in whole physical pixels, rounded
/// outwards and clipped to the target; `None` if nothing of it is on the target.
pub fn scissor(r: Rect, scale: f32, (w, h): (u32, u32)) -> Option<[u32; 4]> {
    let x0 = (r.x * scale).floor().clamp(0.0, w as f32) as u32;
    let y0 = (r.y * scale).floor().clamp(0.0, h as f32) as u32;
    let x1 = ((r.x + r.w) * scale).ceil().clamp(0.0, w as f32) as u32;
    let y1 = ((r.y + r.h) * scale).ceil().clamp(0.0, h as f32) as u32;
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

fn phys(r: Rect, scale: f32) -> [f32; 4] {
    [r.x * scale, r.y * scale, r.w * scale, r.h * scale]
}

/// The background drawn in place of its quad, as the clear colour or (a gradient)
/// the backdrop: the very first quad (nothing is drawn beneath it), when it is
/// opaque (every colour of any gradient too), square, borderless and covers the whole
/// target, clip included.
pub(crate) fn backdrop(list: &DrawList, (w, h): (u32, u32), scale: f32) -> Option<&QuadItem> {
    let q = list.layers.first()?.quads.first()?;
    let covers = |r: Rect| {
        r.x * scale <= 0.0
            && r.y * scale <= 0.0
            && (r.x + r.w) * scale >= w as f32
            && (r.y + r.h) * scale >= h as f32
    };
    // The backdrop's mesh doesn't repeat a gradient or go round one: a
    // repeating or conic one is drawn as a quad.
    let opaque = q.color.0[3] == 255
        && q.gradient.as_ref().is_none_or(|g| {
            g.is_opaque() && !g.repeating && !matches!(g.shape, crate::scene::GradientShape::Conic { .. })
        });
    let plain = opaque && q.radius <= 0.0 && q.border_width <= 0.0 && !q.is_shadow();
    (plain && covers(q.rect) && covers(q.clip)).then_some(q)
}

#[cfg(test)]
mod background_tests {
    use super::*;
    use crate::headless::{Image, Offscreen};
    use crate::scene::{
        BorderGradient, BorderMode, Extent, Gradient, GradientShape, Layer, Length, QuadItem,
    };

    fn quad(rect: Rect, color: Rgba) -> QuadItem {
        QuadItem {
            rect,
            color,
            border_color: color,
            border_width: 0.0,
            radius: 0.0,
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
    fn gradient(rect: Rect, from: Rgba, to: Rgba, angle: f32) -> QuadItem {
        stops(rect, &[from, to], None, angle)
    }
    fn stops(rect: Rect, colors: &[Rgba], at: Option<&[f32]>, angle: f32) -> QuadItem {
        QuadItem { gradient: Gradient::new(colors, at, angle), ..quad(rect, colors[0]) }
    }
    /// Rings through `colors` round `center` (fractions of `rect`), out to `size`.
    fn radial(
        rect: Rect,
        colors: &[Rgba],
        at: Option<&[f32]>,
        circle: bool,
        center: [f32; 2],
        size: Extent,
    ) -> QuadItem {
        let shape = GradientShape::Radial { circle, center: center.map(Length::fraction), size };
        QuadItem {
            gradient: Gradient::new(colors, at, 180.0).map(|g| g.with_shape(shape)),
            ..quad(rect, colors[0])
        }
    }
    fn list(quads: Vec<QuadItem>) -> DrawList {
        DrawList { layers: vec![Layer { quads, ..Layer::default() }], ..DrawList::default() }
    }
    const GREY: Rgba = Rgba([223, 229, 236, 255]);
    const NAVY: Rgba = Rgba([20, 30, 60, 255]);
    const RED: Rgba = Rgba([220, 40, 40, 255]);
    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1720.0, h: 720.0 };

    #[test]
    fn a_plain_full_screen_background_becomes_the_clear() {
        // 1720x720 logical at scale 2 is 3440x1440 physical.
        let flat = list(vec![quad(SCREEN, GREY)]);
        assert_eq!(backdrop(&flat, (3440, 1440), 2.0), flat.layers[0].quads.first());
        let bigger = list(vec![quad(Rect { x: -10.0, y: -10.0, w: 2000.0, h: 900.0 }, GREY)]);
        assert_eq!(backdrop(&bigger, (3440, 1440), 2.0).map(|q| q.color), Some(GREY));
    }

    #[test]
    fn a_full_screen_gradient_is_the_backdrop_while_it_is_opaque() {
        let size = (3440, 1440);
        let opaque = list(vec![gradient(SCREEN, GREY, NAVY, 160.0)]);
        assert_eq!(backdrop(&opaque, size, 2.0), opaque.layers[0].quads.first());
        // A see-through end would show what's under it, so it's drawn as a quad.
        let fading = list(vec![gradient(SCREEN, GREY, Rgba([20, 30, 60, 128]), 160.0)]);
        assert_eq!(backdrop(&fading, size, 2.0), None);
        // So would a see-through colour in the middle.
        let holed = list(vec![stops(SCREEN, &[GREY, Rgba::TRANSPARENT, NAVY], None, 160.0)]);
        assert_eq!(backdrop(&holed, size, 2.0), None);
    }

    #[test]
    fn anything_else_is_drawn_as_a_quad() {
        let size = (3440, 1440);
        let translucent = quad(SCREEN, Rgba([223, 229, 236, 200]));
        let rounded = QuadItem { radius: 8.0, ..quad(SCREEN, GREY) };
        let bordered = QuadItem { border_width: 1.0, ..quad(SCREEN, GREY) };
        let clipped = QuadItem { clip: Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, ..quad(SCREEN, GREY) };
        let short = quad(Rect { h: 700.0, ..SCREEN }, GREY);
        for q in [translucent, rounded, bordered, clipped, short] {
            assert_eq!(backdrop(&list(vec![q.clone()]), size, 2.0), None, "{q:?}");
        }
        // Only the first quad: one drawn over another can't become the clear.
        let window = quad(Rect { x: 10.0, y: 10.0, w: 100.0, h: 100.0 }, GREY);
        assert_eq!(backdrop(&list(vec![window, quad(SCREEN, GREY)]), size, 2.0), None);
        assert_eq!(backdrop(&DrawList::default(), size, 2.0), None);
    }

    #[test]
    fn a_quads_gradient_colours_and_stops_go_to_the_gpu_padded_with_the_last() {
        let q = stops(SCREEN, &[GREY, RED, NAVY], Some(&[0.0, 0.3, 1.0]), 180.0);
        let inst = GradientInstance::of(&q, 1.0);
        assert_eq!(inst.params[3], KIND_LINEAR);
        let [g, r, n] = [GREY, RED, NAVY].map(premultiplied);
        assert_eq!(inst.colors[..4], [g, r, n, n]);
        assert!(inst.colors[3..].iter().all(|&c| c == n), "padded with the last");
        assert_eq!(inst.stops[..4], [0.0, 0.3, 1.0, 1.0]);
        assert!(inst.stops[3..].iter().all(|&s| s == 1.0));
        // A plain quad in the gradient pipeline says it has none: its colour alone.
        let plain = GradientInstance::of(&quad(SCREEN, GREY), 1.0);
        assert_eq!((plain.params[3], plain.colors[0]), (KIND_NONE, g));
        // The two layouts are what the pipelines say they are.
        assert_eq!(std::mem::size_of::<QuadInstance>(), 80);
        assert_eq!(std::mem::size_of::<GradientInstance>(), 28 * 16);
        // Its grain goes in its effects.
        let grained = QuadItem { gradient: q.gradient.map(|g| g.with_grain(0.25)), ..q };
        assert_eq!(GradientInstance::of(&grained, 1.0).effects, [0.25, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_radial_quad_gives_the_gpu_its_centre_and_radii_in_physical_px() {
        let rect = Rect { x: 10.0, y: 20.0, w: 100.0, h: 40.0 };
        let q = radial(rect, &[RED, NAVY], None, false, [0.25, 0.5], Extent::Px(30.0, 10.0));
        let inst = GradientInstance::of(&q, 2.0);
        assert_eq!(inst.params[3], KIND_RADIAL);
        // From the rect's corner, not the screen's: 25 across, 20 down, doubled.
        assert_eq!(inst.line, [50.0, 40.0, 60.0, 20.0]);
        // Stops placed in px are a share of the x radius, as CSS's ray runs right.
        use crate::scene::{ColorStop, StopAt};
        let px = |px| ColorStop::new(RED, Some(StopAt::Px(px)));
        let shape = GradientShape::Radial {
            circle: true,
            center: [Length::fraction(0.5); 2],
            size: Extent::Px(40.0, 40.0),
        };
        let g = Gradient::from_stops(&[px(10.0), px(30.0)], shape);
        let at = GradientInstance::of(&QuadItem { gradient: g, ..quad(rect, RED) }, 2.0).stops;
        assert!((at[0] - 0.25).abs() < 1e-6 && (at[1] - 0.75).abs() < 1e-6, "{at:?}");
    }

    #[test]
    fn only_a_conic_gradient_or_one_of_more_than_eight_stops_takes_the_full_shaders() {
        let rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let kind = |n: usize| {
            let colors: Vec<Rgba> = (0..n).map(|i| if i % 2 == 0 { RED } else { NAVY }).collect();
            GradientInstance::of(&stops(rect, &colors, None, 90.0), 1.0).params[3]
        };
        assert_eq!(kind(8), KIND_LINEAR);
        assert_eq!(kind(9), KIND_LINEAR + KIND_MANY);
        assert_eq!(shape_of(kind(9)), KIND_LINEAR);
        // Only those, and conic ones, take the full shaders.
        assert!(!full_kind(kind(8)) && full_kind(kind(9)));
        assert!(full_kind(KIND_CONIC) && full_kind(KIND_CONIC + KIND_REPEATING));
        assert!(!full_kind(KIND_RADIAL + KIND_REPEATING) && !full_kind(KIND_NONE));
        // Eight stops fill the first two vec4s, which is all the shader reads;
        // the rest repeat the last.
        let at = GradientInstance::of(&stops(rect, &[RED; 8], None, 90.0), 1.0).stops;
        assert!(at[8..].iter().all(|&a| a == at[7]), "{at:?}");
    }

    #[test]
    fn stops_placed_in_pixels_land_where_the_rect_puts_them() {
        use crate::scene::{ColorStop, Gradient, StopAt};
        let px = |px| ColorStop::new(RED, Some(StopAt::Px(px)));
        let g =
            Gradient::from_stops(&[px(10.0), px(30.0)], crate::scene::GradientShape::Linear { angle: 180.0 })
                .unwrap();
        let q = QuadItem { gradient: Some(g), ..quad(Rect { x: 0.0, y: 0.0, w: 50.0, h: 40.0 }, RED) };
        // 40 tall, at twice the pixels: the same fractions either way.
        for scale in [1.0, 2.0] {
            let at = GradientInstance::of(&q, scale).stops;
            assert!((at[0] - 0.25).abs() < 1e-6 && (at[1] - 0.75).abs() < 1e-6, "{at:?} at {scale}");
        }
    }

    /// Render `list` at `w` by `h`, or `None` without a GPU.
    fn draw(list: &DrawList, w: u32, h: u32) -> Option<Image> {
        match crate::headless::render(list, w, h, 1.0) {
            Ok(img) => Some(img),
            Err(e) => {
                eprintln!("no GPU adapter: skipped ({e})");
                None
            }
        }
    }
    /// Within `by` of `b` in every channel: the dither moves a pixel up to a step
    /// either way, and a row is a little way along the gradient.
    fn near(a: [u8; 4], b: Rgba, by: u8) -> bool {
        a.iter().zip(b.0).all(|(&x, y)| x.abs_diff(y) <= by)
    }

    #[test]
    fn the_backdrop_shades_from_one_colour_to_the_other() {
        let screen = Rect { x: 0.0, y: 0.0, w: 64.0, h: 256.0 };
        let Some(img) = draw(&list(vec![gradient(screen, GREY, NAVY, 180.0)]), 64, 256) else { return };
        assert!(near(img.pixel(10, 0), GREY, 2), "top: {:?}", img.pixel(10, 0));
        assert!(near(img.pixel(10, 255), NAVY, 4), "bottom: {:?}", img.pixel(10, 255));
        let middle = img.pixel(10, 128);
        assert!((NAVY.0[0]..GREY.0[0]).contains(&middle[0]), "middle: {middle:?}");
        // Every row at least as dark as the one above it, but for the dither.
        let red = |y| (0..64).map(|x| img.pixel(x, y)[0] as u32).sum::<u32>() / 64;
        assert!((1..256).all(|y| red(y) <= red(y - 1) + 1));
    }

    #[test]
    fn a_shadow_fades_out_over_its_blur_either_side_of_its_shape() {
        // A shape 100 across, 20 from each side of a 140 square rect (the blur),
        // in black on white.
        let white = Rgba([255, 255, 255, 255]);
        let screen = Rect { x: 0.0, y: 0.0, w: 140.0, h: 140.0 };
        let shadow = QuadItem { blur: 20.0, radius: 10.0, ..quad(screen, Rgba([0, 0, 0, 255])) };
        let Some(img) = draw(&list(vec![quad(screen, white), shadow]), 140, 140) else { return };
        let red = |x: u32| img.pixel(x, 70)[0];
        // Solid well inside the shape, gone at the rect's edge, about half on the
        // shape's edge (x = 20), and lighter all the way out.
        assert!(red(70) < 8, "middle: {}", red(70));
        assert!(red(0) > 250, "edge: {}", red(0));
        let half = white.to_linear()[0] * 0.5;
        let lin = Rgba([red(20), 0, 0, 255]).to_linear()[0];
        assert!((lin - half).abs() < 0.08, "on the shape's edge: {} (linear {lin})", red(20));
        assert!((1..=40).all(|x| red(x) <= red(x - 1)), "lighter outwards");
        // Never the anti-aliased box a plain quad of that colour would be: soft at 10.
        assert!((20..250).contains(&red(10)), "partway: {}", red(10));
    }

    #[test]
    fn a_three_colour_backdrop_passes_through_its_middle_colour_where_its_stop_is() {
        let screen = Rect { x: 0.0, y: 0.0, w: 64.0, h: 200.0 };
        let q = stops(screen, &[GREY, RED, NAVY], Some(&[0.0, 0.3, 1.0]), 180.0);
        let Some(img) = draw(&list(vec![q]), 64, 200) else { return };
        assert!(near(img.pixel(10, 0), GREY, 2), "top: {:?}", img.pixel(10, 0));
        // The stop is at 30%, row 60: the red itself.
        assert!(near(img.pixel(10, 60), RED, 3), "at the stop: {:?}", img.pixel(10, 60));
        assert!(near(img.pixel(10, 199), NAVY, 4), "bottom: {:?}", img.pixel(10, 199));
        // Green falls all the way to the red, then turns: red is its low point.
        let green = |y| img.pixel(10, y)[1];
        assert!(green(30) < green(0) && green(30) > green(60), "{} {} {}", green(0), green(30), green(60));
    }

    #[test]
    fn stops_at_the_same_place_make_a_hard_edge() {
        let screen = Rect { x: 0.0, y: 0.0, w: 64.0, h: 100.0 };
        let q = stops(screen, &[GREY, GREY, NAVY, NAVY], Some(&[0.0, 0.5, 0.5, 1.0]), 180.0);
        let Some(img) = draw(&list(vec![q]), 64, 100) else { return };
        for x in [0, 31, 63] {
            assert!((0..49).all(|y| near(img.pixel(x, y), GREY, 2)), "above the edge, column {x}");
            assert!((51..100).all(|y| near(img.pixel(x, y), NAVY, 2)), "below it, column {x}");
        }
    }

    #[test]
    fn a_gentle_gradient_is_dithered_so_it_shows_no_bands() {
        // 12 steps of red over 256 rows: undithered, bands 21 rows tall, each one
        // colour all the way across. Dithered, rows between steps mix the two.
        let screen = Rect { x: 0.0, y: 0.0, w: 64.0, h: 256.0 };
        let (from, to) = (Rgba([120, 120, 120, 255]), Rgba([108, 120, 120, 255]));
        let Some(img) = draw(&list(vec![gradient(screen, from, to, 180.0)]), 64, 256) else { return };
        let mixed = (0..256)
            .filter(|&y| {
                let row: std::collections::HashSet<u8> = (0..64).map(|x| img.pixel(x, y)[0]).collect();
                row.len() > 1
            })
            .count();
        assert!(mixed > 128, "only {mixed} of 256 rows are dithered");
    }

    /// A flat backdrop (a gradient from a colour to itself) with `grain`.
    fn grainy(screen: Rect, c: Rgba, grain: f32) -> QuadItem {
        let q = gradient(screen, c, c, 180.0);
        QuadItem { gradient: q.gradient.map(|g| g.with_grain(grain)), ..q }
    }

    /// A gradient quad takes fs_main, which has no inset shadows' code,
    /// unless it's an inset shadow (with plain quads off), needs the full
    /// shader or has corners of its own. Grain stays in fs_main: in fs_full,
    /// on half the Pi's threads, a big grained gradient cost 5 ms a frame.
    #[test]
    fn inset_shadows_take_the_full_gradient_shader() {
        let rect = Rect { x: 0.0, y: 0.0, w: 64.0, h: 48.0 };
        let pipe = |q: QuadItem| gradient_pipe(&GradientInstance::of(&q, 1.0));
        assert_eq!(pipe(gradient(rect, GREY, NAVY, 90.0)), Pipe::Gradient);
        assert_eq!(pipe(grainy(rect, GREY, 0.5)), Pipe::Gradient);
        assert_eq!(pipe(QuadItem { blur: 8.0, ..quad(rect, GREY) }), Pipe::Gradient, "an outer shadow");
        let inset = Some(crate::scene::Inset { dx: 2.0, dy: 2.0, spread: 1.0 });
        assert_eq!(
            pipe(QuadItem { inset, blur: 4.0, ..quad(rect, GREY) }),
            Pipe::GradientFull,
            "an inset one"
        );
        assert_eq!(pipe(QuadItem { inset, ..quad(rect, GREY) }), Pipe::GradientFull, "a hard inset one");
        let corners = Some(crate::scene::Radii::new([[8.0, 4.0]; 4]));
        assert_eq!(pipe(QuadItem { corners, ..quad(rect, GREY) }), Pipe::Exact);
    }

    #[test]
    fn grain_scatters_pixels_round_the_colour_and_none_leaves_it_flat() {
        let screen = Rect { x: 0.0, y: 0.0, w: 128.0, h: 128.0 };
        let mid = Rgba([110, 120, 130, 255]);
        let Some(flat) = draw(&list(vec![grainy(screen, mid, 0.0)]), 128, 128) else { return };
        assert!((0..128).all(|y| (0..128).all(|x| flat.pixel(x, y) == mid.0)), "no grain, no noise");
        let Some(img) = draw(&list(vec![grainy(screen, mid, 0.5)]), 128, 128) else { return };
        let reds: Vec<i32> = (0..128)
            .flat_map(|y| (0..128).map(move |x| (x, y)))
            .map(|(x, y)| img.pixel(x, y)[0] as i32)
            .collect();
        let mean = reds.iter().sum::<i32>() as f32 / reds.len() as f32;
        assert!((mean - 110.0).abs() < 1.0, "on average the colour: {mean}");
        let spread = reds.iter().map(|r| (r - 110).abs()).max().unwrap();
        let most = (crate::backdrop::GRAIN_STEPS * 0.5).ceil() as i32 + 2;
        assert!(spread > 4 && spread <= most, "within its steps either way: {spread}");
        let distinct: std::collections::HashSet<i32> = reds.iter().copied().collect();
        assert!(distinct.len() > 8, "{} values", distinct.len());
        // Grey grain: the channels move together.
        let p = img.pixel(17, 33);
        let (dr, dg) = (p[0] as i32 - 110, p[1] as i32 - 120);
        assert!((dr - dg).abs() <= 2, "{p:?}");
    }

    /// Grain is fixed to the screen's pixels: drawn again, or redrawn in part
    /// round something that moved, it's the very same.
    #[test]
    fn grain_stays_still_through_a_partial_redraw() {
        let (w, h) = (160u32, 120u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let backdrop = grainy(screen, Rgba([60, 90, 140, 255]), 0.8);
        let tile = |x: f32| quad(Rect { x, y: 40.0, w: 20.0, h: 20.0 }, Rgba([240, 240, 240, 255]));
        let mut target = match crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => return eprintln!("skipping: {e}"),
            Err(e) => panic!("{e}"),
        };
        target.render(&list(vec![backdrop.clone(), tile(20.0)]), 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        let second = list(vec![backdrop, tile(100.0)]);
        let damage =
            [Rect { x: 16.0, y: 36.0, w: 28.0, h: 28.0 }, Rect { x: 96.0, y: 36.0, w: 28.0, h: 28.0 }];
        let mut partial = Vec::new();
        target.render(&second, 1.0, Rgba::BLACK, Some(&damage), |r| partial.extend_from_slice(r)).unwrap();
        let Some(full) = draw(&second, w, h) else { return };
        let differ = (0..partial.len() / 4)
            .filter(|&i| partial[i * 4..i * 4 + 4] != full.pixels[i * 4..i * 4 + 4])
            .count();
        assert_eq!(differ, 0, "pixels differ");
        let Some(again) = draw(&second, w, h) else { return };
        assert!(again.pixels == full.pixels, "the same every time");
    }

    /// Grain on a quad that isn't the backdrop (a widget's background) is keyed
    /// to the quad, not the screen: the quad moved by whole pixels is the same
    /// picture moved, give or take the dither's step, where grain keyed to the
    /// screen would put different noise under it.
    #[test]
    fn grain_on_a_quad_moves_with_it() {
        let (w, h) = (140u32, 110u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let mid = Rgba([110, 120, 130, 255]);
        let card = |x: f32, y: f32| grainy(Rect { x, y, w: 40.0, h: 30.0 }, mid, 0.6);
        let at = |x: f32, y: f32| list(vec![quad(screen, Rgba([20, 20, 20, 255])), card(x, y)]);
        let (Some(a), Some(b)) = (draw(&at(10.0, 10.0), w, h), draw(&at(73.0, 61.0), w, h)) else { return };
        let mut moved = 0;
        let mut reds = std::collections::HashSet::new();
        for y in 0..30 {
            for x in 0..40 {
                let (p, q) = (a.pixel(10 + x, 10 + y), b.pixel(73 + x, 61 + y));
                reds.insert(p[0]);
                moved = moved.max(p.iter().zip(q).map(|(c, d)| c.abs_diff(d)).max().unwrap());
            }
        }
        assert!(reds.len() > 8, "grained: {} values", reds.len());
        assert!(moved <= 1, "the grain moved with the card: off by up to {moved}");
    }

    /// With a solid border round a grained fill (the border pipeline), the grain
    /// is on the fill only.
    #[test]
    fn grain_under_a_border_stays_off_the_border() {
        let (w, h) = (100u32, 80u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let edge = Rgba([200, 40, 40, 255]);
        let card = QuadItem {
            border_width: 4.0,
            border_color: edge,
            ..grainy(Rect { x: 10.0, y: 10.0, w: 60.0, h: 40.0 }, Rgba([110, 120, 130, 255]), 0.8)
        };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), card]), w, h) else { return };
        for (x, y) in [(11, 11), (40, 12), (68, 30), (12, 48)] {
            assert_eq!(img.pixel(x, y), edge.0, "the border at {x}, {y}");
        }
        let inside: std::collections::HashSet<u8> =
            (16..64).flat_map(|x| (16..44).map(move |y| (x, y))).map(|(x, y)| img.pixel(x, y)[0]).collect();
        assert!(inside.len() > 8, "the fill is grained: {} values", inside.len());
    }

    /// An inset shadow, as a pressed button's: dark along the top edge inside
    /// the box, fading down, nothing in the middle or outside the box.
    #[test]
    fn an_inset_shadow_darkens_inside_the_edge_it_falls_from() {
        let (w, h) = (100u32, 80u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let white = Rgba([255, 255, 255, 255]);
        let box_ = Rect { x: 20.0, y: 20.0, w: 60.0, h: 40.0 };
        let shadow = QuadItem {
            radius: 6.0,
            blur: 3.0,
            inset: Some(crate::scene::Inset { dx: 0.0, dy: 4.0, spread: 0.0 }),
            ..quad(box_, Rgba([0, 0, 0, 160]))
        };
        let Some(img) = draw(&list(vec![quad(screen, white), shadow]), w, h) else { return };
        let red = |x, y| img.pixel(x, y)[0];
        assert!(red(50, 20) < 200, "dark at the top edge: {}", red(50, 20));
        assert!(red(50, 22) < red(50, 26), "fading down");
        assert_eq!(red(50, 40), 255, "clear in the middle");
        assert!(red(50, 59) > 230, "barely at the bottom, which it's moved off: {}", red(50, 59));
        assert_eq!(red(50, 18), 255, "nothing outside the box");
        assert_eq!(red(19, 40), 255);
    }

    /// A hard inset ring inside a border: the ring's colour just inside the
    /// border, the border's own colour and the middle untouched.
    #[test]
    fn a_hard_inset_ring_sits_inside_the_border() {
        let (w, h) = (100u32, 80u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let edge = Rgba([40, 40, 200, 255]);
        let card = QuadItem {
            border_width: 2.0,
            border_color: edge,
            ..quad(Rect { x: 20.0, y: 20.0, w: 60.0, h: 40.0 }, Rgba([250, 250, 250, 255]))
        };
        let ring = QuadItem {
            inset: Some(crate::scene::Inset { dx: 0.0, dy: 0.0, spread: 3.0 }),
            ..quad(Rect { x: 22.0, y: 22.0, w: 56.0, h: 36.0 }, Rgba([220, 30, 30, 255]))
        };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), card, ring]), w, h) else { return };
        assert_eq!(img.pixel(20, 40), edge.0, "the border");
        for (x, y) in [(22, 40), (24, 40), (50, 23), (77, 40)] {
            assert_eq!(img.pixel(x, y), [220, 30, 30, 255], "the ring at {x}, {y}");
        }
        assert_eq!(img.pixel(50, 40), [250, 250, 250, 255], "the middle");
        assert_eq!(img.pixel(26, 40), [250, 250, 250, 255], "just past the ring");
    }

    /// A still backdrop drawn once into its cache and from it after: whole frames
    /// and partial ones, the very pixels its mesh draws every time.
    #[test]
    fn a_cached_backdrop_draws_what_its_mesh_does() {
        let (w, h) = (240u32, 150u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let rings = radial(
            screen,
            &[Rgba([209, 89, 5, 255]), Rgba([175, 29, 94, 255]), Rgba([2, 1, 4, 255])],
            None,
            false,
            [0.4, 0.6],
            Extent::FarthestCorner,
        );
        let backdrop = QuadItem { gradient: rings.gradient.map(|g| g.with_grain(1.0)), ..rings };
        let tile = |x: f32| quad(Rect { x, y: 40.0, w: 30.0, h: 30.0 }, Rgba([240, 240, 240, 255]));
        let frames = [None, None, Some(vec![Rect { x: 10.0, y: 30.0, w: 120.0, h: 50.0 }])];
        let target = |cache: bool| {
            let mut t = crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_backdrop_cache(cache);
            Some(t)
        };
        let (Some(mut mesh), Some(mut cached)) = (target(false), target(true)) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // The first frame draws the mesh, the second fills the cache, the third
        // (partial) draws from it.
        for (i, damage) in frames.iter().enumerate() {
            let l = list(vec![backdrop.clone(), tile(20.0 + 30.0 * i as f32)]);
            let frame = |t: &mut crate::headless::Offscreen| {
                let mut pixels = Vec::new();
                t.render(&l, 1.0, Rgba::BLACK, damage.as_deref(), |r| pixels.extend_from_slice(r)).unwrap();
                pixels
            };
            let (want, got) = (frame(&mut mesh), frame(&mut cached));
            let differ = want.chunks(4).zip(got.chunks(4)).filter(|(a, b)| a != b).count();
            assert_eq!(differ, 0, "frame {i}: {differ} pixels differ");
        }
    }

    /// A frame that leaves the background out (#715), blended over the background
    /// as the display hardware does (premultiplied, on the stored sRGB values),
    /// looks like the frame drawn with it: exactly where nothing's partly
    /// transparent, and close at shadows and anti-aliased corners, where the
    /// hardware blends stored values rather than light.
    #[test]
    fn a_frame_without_its_background_blends_over_it_to_the_same_picture() {
        let (w, h) = (240u32, 150u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let rings = radial(
            screen,
            &[Rgba([209, 89, 5, 255]), Rgba([175, 29, 94, 255]), Rgba([2, 1, 4, 255])],
            None,
            false,
            [0.4, 0.6],
            Extent::FarthestCorner,
        );
        let background = QuadItem { gradient: rings.gradient.map(|g| g.with_grain(1.0)), ..rings };
        let window = Rect { x: 60.0, y: 40.0, w: 110.0, h: 70.0 };
        // A window's shadow as the system sheet casts it, light and dark.
        let shadow = |dark: bool| QuadItem {
            blur: 24.0,
            radius: 8.0,
            ..quad(Rect { y: window.y + 8.0, ..window }, Rgba([0, 0, 0, if dark { 128 } else { 56 }]))
        };
        let body = QuadItem { radius: 8.0, ..quad(window, Rgba([236, 236, 240, 255])) };
        let frame = |transparent: bool, l: &DrawList, damage: Option<&[Rect]>| {
            let mut t = crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_transparent_backdrop(transparent);
            let mut pixels = Vec::new();
            if damage.is_some() {
                // A partial frame over a whole one of something else, as on screen.
                t.render(&list(vec![quad(screen, Rgba([9, 200, 9, 255]))]), 1.0, Rgba::BLACK, None, |_| ())
                    .ok()?;
            }
            t.render(l, 1.0, Rgba::BLACK, damage, |r| pixels.extend_from_slice(r)).ok()?;
            Some(pixels)
        };
        let Some(plane) = frame(false, &list(vec![background.clone()]), None) else {
            return eprintln!("no GPU adapter: skipped");
        };
        for (dark, damage) in [(false, None), (true, None), (true, Some(vec![screen]))] {
            let l = list(vec![background.clone(), shadow(dark), body.clone()]);
            let want = frame(false, &l, None).unwrap();
            let got = frame(true, &l, damage.as_deref()).unwrap();
            let (mut worst, mut differ) = (0u8, 0usize);
            let mut composite = Vec::with_capacity(want.len());
            for ((f, b), want) in got.chunks(4).zip(plane.chunks(4)).zip(want.chunks(4)) {
                let a = f32::from(f[3]) / 255.0;
                for c in 0..3 {
                    let blended = (f32::from(f[c]) + f32::from(b[c]) * (1.0 - a)).round().min(255.0) as u8;
                    let d = blended.abs_diff(want[c]);
                    worst = worst.max(d);
                    differ += usize::from(d > 1);
                    composite.push(blended);
                }
                composite.push(255);
            }
            // BG_PLANE_SHOTS=dir: the two pictures, to look at.
            if let Ok(dir) = std::env::var("BG_PLANE_SHOTS") {
                let name = format!("{dir}/dark-{dark}-partial-{}", damage.is_some());
                for (what, pixels) in [("gpu", want.clone()), ("plane", composite)] {
                    let img = crate::headless::Image { width: w, height: h, pixels };
                    img.save_png(std::path::Path::new(&format!("{name}-{what}.png"))).unwrap();
                }
            }
            // Where the background shows the frame is clear, and the window opaque.
            assert_eq!(got[3], 0, "the corner shows the background");
            let at = |x: u32, y: u32| &got[((y * w + x) * 4) as usize..][..4];
            assert_eq!(at(115, 75)[3], 255, "the window is opaque");
            eprintln!(
                "dark {dark}, partial {}: {differ} channel values off by more than 1, at most {worst}",
                damage.is_some()
            );
            // Measured: 65 at most, at the window's anti-aliased edges (a pale edge
            // over a dark background blends darker on stored values); the window
            // plane's windows have blended so since #167.
            assert!(worst <= 70, "blended over the plane, a value is {worst} off");
        }
    }

    /// A film with the frame over it, cropped to what's drawn there
    /// ([`crate::overlay::take_under`]), looks like the frame that has both.
    #[test]
    fn a_film_under_its_controls_looks_as_if_drawn_with_them() {
        let (w, h) = (240u32, 150u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let film = Rgba([60, 120, 200, 255]);
        let film_at = Rect { x: 20.0, w: 200.0, ..screen };
        let bar = quad(Rect { h: 20.0, ..screen }, Rgba([40, 40, 44, 242]));
        let button = QuadItem {
            radius: 6.0,
            ..quad(Rect { x: 100.0, y: 30.0, w: 40.0, h: 20.0 }, Rgba([236, 236, 240, 255]))
        };
        let frame = |l: &DrawList, transparent: bool| {
            let mut t = crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_transparent_backdrop(transparent);
            let mut pixels = Vec::new();
            t.render(l, 1.0, Rgba::BLACK, None, |r| pixels.extend_from_slice(r)).ok()?;
            Some(pixels)
        };
        let black = quad(screen, Rgba::BLACK);
        let both = list(vec![black.clone(), quad(film_at, film), bar.clone(), button.clone()]);
        let Some(want) = frame(&both, false) else { return eprintln!("no GPU adapter: skipped") };
        let over = frame(&list(vec![black, bar, button]), true).unwrap();
        let mut worst = 0;
        for (i, (over, want)) in over.chunks(4).zip(want.chunks(4)).enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            // Outside the area shown, 2 px round what's drawn, there's nothing to miss.
            assert!(y < 52 || over == [0; 4], "{over:?} at {x}, {y}");
            let film = if (20..220).contains(&x) { film } else { Rgba::BLACK };
            let a = f32::from(over[3]) / 255.0;
            for c in 0..3 {
                let shown = f32::from(over[c]) + f32::from(film.0[c]) * (1.0 - a);
                worst = worst.max((shown.round().min(255.0) as u8).abs_diff(want[c]));
            }
        }
        eprintln!("a film under its controls: values off by at most {worst}");
        // The button's corners, as with the background on its plane (above).
        assert!(worst <= 70, "a value is {worst} off");
    }

    /// Snow drawn on its plane at half size (#716), scaled up as the display does
    /// and the frame without it blended over, looks like snow drawn with the frame:
    /// the same flakes in the same places, only softer.
    #[test]
    fn snow_at_half_size_on_its_plane_looks_like_snow_in_the_frame() {
        use crate::bg_plane::{PlaneBackground, leave_out};
        let (w, h) = (480u32, 300u32);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let night = stops(screen, &[Rgba([10, 16, 40, 255]), Rgba([40, 52, 92, 255])], None, 180.0);
        let window = Rect { x: 120.0, y: 70.0, w: 220.0, h: 140.0 };
        let shadow = QuadItem {
            blur: 24.0,
            radius: 8.0,
            ..quad(Rect { y: window.y + 8.0, ..window }, Rgba([0, 0, 0, 128]))
        };
        let body = QuadItem { radius: 8.0, ..quad(window, Rgba([236, 236, 240, 255])) };
        let mut l = list(vec![night, shadow, body]);
        l.particles = Some(crate::background::Particles { time: 7.5, per_megapixel: 3000.0 });
        let render = |l: &DrawList, (w, h): (u32, u32), scale: f32, transparent: bool| {
            let mut t = crate::headless::Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_transparent_backdrop(transparent);
            let mut pixels = Vec::new();
            t.render(l, scale, Rgba::BLACK, None, |r| pixels.extend_from_slice(r)).ok()?;
            Some(pixels)
        };
        let Some(want) = render(&l, (w, h), 1.0, false) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let bg = PlaneBackground::of(&l, (w, h), 1.0, None).expect("the plane holds it");
        let size = bg.buffer_size((w, h), 1.0);
        assert_eq!(size, (w / 2, h / 2));
        let plane = render(&bg.list(), size, bg.scale(1.0), false).unwrap();
        let mut frame_list = l.clone();
        leave_out(&mut frame_list, None);
        let frame = render(&frame_list, (w, h), 1.0, true).unwrap();
        // Scaled up bilinearly, as the HVS filters, then the frame blended over.
        let at = |x: usize, y: usize, c: usize| f32::from(plane[(y * size.0 as usize + x) * 4 + c]);
        let mut composite = Vec::with_capacity(want.len());
        let (mut total, mut window_off) = (0.0f64, 0u8);
        for y in 0..h as usize {
            for x in 0..w as usize {
                let fx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, size.0 as f32 - 1.0);
                let fy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, size.1 as f32 - 1.0);
                let (x0, y0) = (fx as usize, fy as usize);
                let (x1, y1) = ((x0 + 1).min(size.0 as usize - 1), (y0 + 1).min(size.1 as usize - 1));
                let (ax, ay) = (fx - x0 as f32, fy - y0 as f32);
                let i = (y * w as usize + x) * 4;
                let a = f32::from(frame[i + 3]) / 255.0;
                for c in 0..3 {
                    let top = at(x0, y0, c) * (1.0 - ax) + at(x1, y0, c) * ax;
                    let bottom = at(x0, y1, c) * (1.0 - ax) + at(x1, y1, c) * ax;
                    let under = top * (1.0 - ay) + bottom * ay;
                    let v = (f32::from(frame[i + c]) + under * (1.0 - a)).round().min(255.0) as u8;
                    total += f64::from(v.abs_diff(want[i + c]));
                    if window.contains(x as f32 + 0.5, y as f32 + 0.5) && a == 1.0 {
                        window_off = window_off.max(v.abs_diff(want[i + c]));
                    }
                    composite.push(v);
                }
                composite.push(255);
            }
        }
        if let Ok(dir) = std::env::var("BG_PLANE_SHOTS") {
            for (what, pixels) in [("snow-gpu", want.clone()), ("snow-plane", composite)] {
                let img = crate::headless::Image { width: w, height: h, pixels };
                img.save_png(std::path::Path::new(&format!("{dir}/{what}.png"))).unwrap();
            }
        }
        let mean = total / f64::from(w * h * 3);
        eprintln!(
            "snow on its plane: values off by {mean:.2} on average, the window by at most {window_off}"
        );
        assert_eq!(window_off, 0, "the window is the frame's own");
        // Measured 2.5: the flakes are softer drawn at half size and scaled up.
        assert!(mean < 4.0, "off by {mean:.2} on average");
        // There is snow on the plane: flakes are brighter than the night sky.
        let bright = plane.chunks(4).filter(|p| p[0] > 120).count();
        assert!(bright > 50, "{bright} snowy pixels");
    }

    /// The middle of a wide gradient's middle row, drawn as a quad (not the
    /// backdrop: over a black background) and as the backdrop.
    fn middles(colors: &[Rgba], at: Option<&[f32]>) -> Option<([u8; 4], [u8; 4])> {
        let screen = Rect { x: 0.0, y: 0.0, w: 256.0, h: 16.0 };
        let window = QuadItem { radius: 1.0, ..stops(screen, colors, at, 90.0) };
        let quad = draw(&list(vec![quad(screen, Rgba::BLACK), window]), 256, 16)?;
        let backdrop = draw(&list(vec![stops(screen, colors, at, 90.0)]), 256, 16)?;
        Some((quad.pixel(128, 8), backdrop.pixel(128, 8)))
    }

    #[test]
    fn colours_blend_in_srgb_as_css_does_on_both_paths() {
        // Red to blue is sRGB (128, 0, 128) halfway, as in a browser; blended in
        // linear light it would be (188, 0, 188).
        let (r, b) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        let Some((quad, backdrop)) = middles(&[r, b], None) else { return };
        let want = Rgba([128, 0, 128, 255]);
        assert!(near(quad, want, 2), "quad: {quad:?}");
        assert!(near(backdrop, want, 2), "backdrop: {backdrop:?}");
    }

    #[test]
    fn a_fade_to_transparent_keeps_its_hue() {
        // Premultiplied, red to transparent is red at half strength halfway, over
        // black (128, 0, 0): not a darkened red going see-through.
        let (r, clear) = (Rgba([255, 0, 0, 255]), Rgba::TRANSPARENT);
        let screen = Rect { x: 0.0, y: 0.0, w: 256.0, h: 16.0 };
        let white = Rgba([255, 255, 255, 255]);
        let Some(img) =
            draw(&list(vec![quad(screen, white), stops(screen, &[r, clear], None, 90.0)]), 256, 16)
        else {
            return;
        };
        // Over white, half red: full red, and green and blue at half (linear) white.
        let [red, green, blue, _] = img.pixel(128, 8);
        assert!(red >= 253, "{:?}", img.pixel(128, 8));
        assert!(green.abs_diff(blue) <= 2 && (180..=195).contains(&green), "{:?}", img.pixel(128, 8));
    }

    #[test]
    fn a_repeating_gradient_starts_over_past_its_last_stop_on_every_path() {
        // Red then blue, 20px each across 200: the run 0 to 40 tiles the width.
        let (r, b) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        let screen = Rect { x: 0.0, y: 0.0, w: 200.0, h: 16.0 };
        let stripes = |rect: Rect| {
            let g =
                Gradient::new(&[r, r, b, b], Some(&[0.0, 0.1, 0.1, 0.2]), 90.0).unwrap().with_repeating(true);
            QuadItem { gradient: Some(g), ..quad(rect, r) }
        };
        let check = |img: &Image, what: &str| {
            for (x, want) in [(10, r), (30, b), (90, r), (110, b), (170, r), (190, b)] {
                assert!(near(img.pixel(x, 8), want, 2), "{what}, x {x}: {:?}", img.pixel(x, 8));
            }
        };
        // As a quad, over black; as the whole screen (which isn't the backdrop's
        // mesh, as that doesn't repeat); and with a solid border, which the border
        // pipeline draws.
        let window = QuadItem { radius: 1.0, ..stripes(screen) };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), window]), 200, 16) else { return };
        check(&img, "a quad");
        let Some(img) = draw(&list(vec![stripes(screen)]), 200, 16) else { return };
        check(&img, "the background");
        let outer = Rect { x: -1.0, y: -1.0, w: 202.0, h: 18.0 };
        let bordered =
            QuadItem { border_width: 1.0, border_color: Rgba::BLACK, radius: 1.0, ..stripes(outer) };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), bordered]), 200, 16) else { return };
        check(&img, "inside a border");
    }

    #[test]
    fn eight_stops_draw_and_stops_past_the_ends_carry_on() {
        let c = |v: u8| Rgba([v, v, v, 255]);
        let eight: Vec<Rgba> = (0..8).map(|i| c(i * 32)).collect();
        let at: Vec<f32> = (0..8).map(|i| i as f32 / 7.0).collect();
        let screen = Rect { x: 0.0, y: 0.0, w: 224.0, h: 16.0 };
        let window = QuadItem { radius: 1.0, ..stops(screen, &eight, Some(&at), 90.0) };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), window]), 224, 16) else { return };
        // Each stop's colour where it is: the last at the far end.
        for (i, &want) in eight.iter().enumerate().skip(1).take(6) {
            let x = (i as f32 / 7.0 * 224.0) as u32;
            assert!(near(img.pixel(x, 8), want, 3), "stop {i} at {x}: {:?}", img.pixel(x, 8));
        }
        assert!(near(img.pixel(222, 8), c(224), 3), "the last: {:?}", img.pixel(222, 8));
        // Black at -100% and white at 100%: black isn't reached, the start is mid grey.
        let (k, w) = (Rgba::BLACK, Rgba([255, 255, 255, 255]));
        let Some((quad, backdrop)) = middles(&[k, w], Some(&[-1.0, 1.0])) else { return };
        let want = Rgba([191, 191, 191, 255]);
        assert!(near(quad, want, 2) && near(backdrop, want, 2), "{quad:?} {backdrop:?}");
    }

    #[test]
    fn a_gradient_on_any_rect_draws_too() {
        // A rounded window with a gradient left to right, over a flat backdrop.
        let window = QuadItem {
            radius: 8.0,
            ..gradient(Rect { x: 8.0, y: 8.0, w: 112.0, h: 48.0 }, GREY, NAVY, 90.0)
        };
        let screen = Rect { x: 0.0, y: 0.0, w: 128.0, h: 64.0 };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), window]), 128, 64) else { return };
        // Sampled a pixel in from each end, a little way along the gradient.
        assert!(near(img.pixel(8, 32), GREY, 3), "left: {:?}", img.pixel(8, 32));
        assert!(near(img.pixel(119, 32), NAVY, 8), "right: {:?}", img.pixel(119, 32));
        let red = |x| img.pixel(x, 32)[0];
        assert!((9..120).all(|x| red(x) <= red(x - 1) + 1), "it darkens left to right");
        assert_eq!(img.pixel(8, 8), [0, 0, 0, 255], "the rounded corner shows the backdrop");
    }

    /// A title bar rounder than half its height is drawn as the top of a taller
    /// quad: its gradient mustn't move.
    #[test]
    fn a_gradient_in_a_taller_box_looks_the_same_over_the_top_of_it() {
        let bar = Rect { x: 0.0, y: 0.0, w: 120.0, h: 27.0 };
        let px = |c, at| crate::scene::ColorStop::new(c, Some(crate::scene::StopAt::Px(at)));
        let stripes = |angle| {
            let stops = [px(RED, 0.0), px(RED, 9.0), px(GREY, 10.0), px(GREY, 19.0), px(RED, 20.0)];
            let shape = GradientShape::Linear { angle };
            Gradient::from_stops(&stops, shape).unwrap().with_repeating(true)
        };
        let to = |shape| Gradient::new(&[RED, GREY, NAVY], None, 0.0).unwrap().with_shape(shape);
        let center = [Length::fraction(0.3), Length::fraction(0.8)];
        for g in [
            stripes(45.0),
            stripes(200.0),
            to(GradientShape::Linear { angle: 0.0 }),
            to(GradientShape::Linear { angle: 180.0 }),
            to(GradientShape::Linear { angle: 90.0 }),
            to(GradientShape::ToCorner { right: true, bottom: false }),
            to(GradientShape::Radial { circle: false, center, size: Extent::FarthestCorner }),
            to(GradientShape::Conic { from: 30.0, center }),
        ] {
            let taller = QuadItem {
                gradient: Some(g.in_taller(bar.w, bar.h, 54.0)),
                clip: bar,
                ..quad(Rect { h: 54.0, ..bar }, RED)
            };
            let own = QuadItem { gradient: Some(g.clone()), ..quad(bar, RED) };
            let (Some(a), Some(b)) = (draw(&list(vec![own]), 120, 27), draw(&list(vec![taller]), 120, 27))
            else {
                return;
            };
            let most = a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(most <= Some(3), "{:?}: {most:?}", g.shape);
            // And in a box bigger on every side.
            let bigger = QuadItem {
                gradient: Some(g.in_box((bar.w, bar.h), (30.0, 20.0), (170.0, 60.0))),
                clip: bar,
                ..quad(Rect { x: -30.0, y: -20.0, w: 170.0, h: 60.0 }, RED)
            };
            let Some(b) = draw(&list(vec![bigger]), 120, 27) else { return };
            let most = a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(most <= Some(3), "bigger, {:?}: {most:?}", g.shape);
        }
    }

    /// A `fill` rect with a border `width` wide shaded left to right through
    /// `colors` at `at`, filling it as `mode` says.
    fn bordered(
        rect: Rect,
        fill: Rgba,
        width: f32,
        radius: f32,
        colors: &[Rgba],
        at: &[f32],
        mode: BorderMode,
    ) -> QuadItem {
        let gradient = Gradient::new(colors, Some(at), 90.0).unwrap();
        QuadItem {
            border_width: width,
            radius,
            border_gradient: Some(BorderGradient { gradient, mode }),
            ..quad(rect, fill)
        }
    }
    const GREEN: Rgba = Rgba([30, 160, 60, 255]);
    /// The 160 by 120 rect the border tests draw, at 20, 20 on a 200 by 160 screen.
    const BOXED: Rect = Rect { x: 20.0, y: 20.0, w: 160.0, h: 120.0 };
    /// Over black, the 200 by 160 screen.
    fn on_black(q: QuadItem) -> Option<Image> {
        draw(&list(vec![quad(Rect { x: 0.0, y: 0.0, w: 200.0, h: 160.0 }, Rgba::BLACK), q]), 200, 160)
    }

    #[test]
    fn a_gradient_border_shades_its_band_and_never_the_fill() {
        // Red on the left half, navy on the right, hard between.
        let q = bordered(
            BOXED,
            GREY,
            12.0,
            0.0,
            &[RED, RED, NAVY, NAVY],
            &[0.0, 0.5, 0.5, 1.0],
            BorderMode::Layered,
        );
        let Some(img) = on_black(q) else { return };
        let at = |x: u32, y: u32| img.pixel(x, y);
        // The band, on each side and in its corners: the colour of its half.
        for (x, y, c) in
            [(25, 80, RED), (174, 80, NAVY), (60, 25, RED), (140, 134, NAVY), (21, 21, RED), (178, 138, NAVY)]
        {
            assert!(near(at(x, y), c, 2), "band at {x}, {y}: {:?}", at(x, y));
        }
        // Inside the band the fill, right up to it, whichever half.
        for (x, y) in [(33, 80), (166, 80), (100, 33), (100, 126), (100, 80)] {
            assert!(near(at(x, y), GREY, 2), "fill at {x}, {y}: {:?}", at(x, y));
        }
        // Outside, what was there.
        assert!(near(at(18, 80), Rgba::BLACK, 0), "{:?}", at(18, 80));
    }

    #[test]
    fn a_gradient_border_follows_the_radius() {
        // A radius of 30: the corner's centre is at 50, 50, and the band 18 to 30
        // from it.
        let q = bordered(
            BOXED,
            GREY,
            12.0,
            30.0,
            &[RED, RED, NAVY, NAVY],
            &[0.0, 0.5, 0.5, 1.0],
            BorderMode::Layered,
        );
        let Some(img) = on_black(q) else { return };
        // On the diagonal, 24 from the centre: the band.
        assert!(near(img.pixel(33, 33), RED, 2), "{:?}", img.pixel(33, 33));
        // 12 from it: the fill. 33 from it: outside, where the square's corner was.
        assert!(near(img.pixel(41, 41), GREY, 2), "{:?}", img.pixel(41, 41));
        assert!(near(img.pixel(26, 26), Rgba::BLACK, 0), "{:?}", img.pixel(26, 26));
        assert!(near(img.pixel(173, 133), Rgba::BLACK, 0), "{:?}", img.pixel(173, 133));
        assert!(near(img.pixel(166, 126), NAVY, 2), "{:?}", img.pixel(166, 126));
    }

    #[test]
    fn a_translucent_fill_shows_a_layered_border_gradient_through_it() {
        let white = Rgba([255, 255, 255, 128]);
        let q = bordered(
            BOXED,
            white,
            12.0,
            8.0,
            &[RED, RED, NAVY, NAVY],
            &[0.0, 0.5, 0.5, 1.0],
            BorderMode::Layered,
        );
        let Some(img) = on_black(q) else { return };
        // Half white over the gradient (as CSS's padding-box over border-box),
        // and that over black: blended in sRGB, as CSS does.
        let over = |c: Rgba| {
            let a = 128.0 / 255.0;
            Rgba(std::array::from_fn(|i| {
                if i == 3 { 255 } else { (255.0 * a + c.0[i] as f32 * (1.0 - a)).round() as u8 }
            }))
        };
        assert!(near(img.pixel(60, 80), over(RED), 3), "{:?} vs {:?}", img.pixel(60, 80), over(RED));
        assert!(near(img.pixel(140, 80), over(NAVY), 3), "{:?} vs {:?}", img.pixel(140, 80), over(NAVY));
        assert!(near(img.pixel(25, 80), RED, 2), "the band: {:?}", img.pixel(25, 80));
    }

    #[test]
    fn a_border_image_is_sliced_and_stretched_nine_ways() {
        // Red to 20 px across, navy to 140, green on: sliced 20 in, so on a border
        // 10 wide red fills the left of it, green the right, navy the middle.
        let (a, b) = (20.0 / 160.0, 140.0 / 160.0);
        let colors = [RED, RED, NAVY, NAVY, GREEN, GREEN];
        let q = bordered(
            BOXED,
            GREY,
            10.0,
            0.0,
            &colors,
            &[0.0, a, a, b, b, 1.0],
            BorderMode::Image { slice: Length::px(20.0) },
        );
        let Some(img) = on_black(q) else { return };
        let at = |x: u32, y: u32| img.pixel(x, y);
        // Along the top: red across the corner (8 in samples 16), navy just past it
        // (12 in samples 21.7, where unsliced it would be red), green at the far
        // corner, navy just short of it (148 in samples 138.3, unsliced green).
        for (x, c) in [(28, RED), (32, NAVY), (100, NAVY), (168, NAVY), (175, GREEN)] {
            assert!(near(at(x, 24), c, 2), "top at {x}: {:?}", at(x, 24));
        }
        // Down the left side, the same red all the way.
        for y in [24, 80, 135] {
            assert!(near(at(24, y), RED, 2), "left at {y}: {:?}", at(24, y));
        }
        assert!(near(at(100, 80), GREY, 2), "the fill: {:?}", at(100, 80));
    }

    #[test]
    fn square_corners_stay_square_in_every_quad_pipeline() {
        // Rounded by 30 but square at the top left and bottom right: the corner
        // pixels there are filled, at the others the curve cuts them off.
        let check = |q: QuadItem, what: &str| {
            let Some(img) = on_black(QuadItem { radius: 30.0, square: 0b0101, ..q }) else { return };
            for (x, y) in [(21, 21), (178, 138)] {
                assert!(!near(img.pixel(x, y), Rgba::BLACK, 8), "{what}: square at {x}, {y}");
            }
            for (x, y) in [(178, 21), (21, 138)] {
                assert!(
                    near(img.pixel(x, y), Rgba::BLACK, 0),
                    "{what}: round at {x}, {y}: {:?}",
                    img.pixel(x, y)
                );
            }
        };
        check(quad(BOXED, GREY), "plain");
        check(
            QuadItem { gradient: Gradient::new(&[RED, NAVY], None, 90.0), ..quad(BOXED, GREY) },
            "gradient",
        );
        check(bordered(BOXED, GREY, 6.0, 0.0, &[GREEN, GREEN], &[0.0, 1.0], BorderMode::Layered), "border");
        // Packed with the radius, so a square corner never changes the radius.
        let q = QuadItem { radius: 30.0, square: 0b1010, ..quad(BOXED, GREY) };
        assert_eq!(packed_radius(&q, 2.0), 60.0 + 10.0 * CORNER_UNIT);
    }

    /// Corners that differ, on a flat box and on a gradient one, both with a
    /// border: each cuts off as much as its own radius does, and the border
    /// follows it.
    #[test]
    fn differing_corners_draw_each_with_its_own_radius() {
        let corners = Some(crate::scene::Radii::new([[40.0; 2], [40.0; 2], [8.0; 2], [0.0; 2]]));
        let boxed = QuadItem {
            corners,
            radius: 40.0,
            square: 0b1000,
            border_width: 4.0,
            border_color: GREEN,
            ..quad(BOXED, GREY)
        };
        let gradient = Gradient::new(&[GREY, GREY], None, 90.0);
        for (what, q) in [("flat", boxed.clone()), ("gradient", QuadItem { gradient, ..boxed })] {
            let Some(img) = on_black(q) else { return };
            let at = |x, y, want| {
                let got = img.pixel(x, y);
                assert!(near(got, want, 3), "{what} at {x}, {y}: {got:?}");
            };
            // 8 in from both sides: outside a corner of 40, inside one of 8.
            at(28, 28, Rgba::BLACK);
            at(171, 28, Rgba::BLACK);
            at(171, 131, GREY);
            at(28, 131, GREY);
            // The corners themselves: only the square one is filled.
            at(179, 139, Rgba::BLACK);
            at(20, 139, GREEN);
            // On the curve of the top left, 2 in from its edge: the border.
            at(33, 33, GREEN);
        }
    }

    /// Dashed and dotted borders, and bars, have a shader of their own
    /// (fs_dashed): in fs_exact their code more than doubled it, and the Pi's
    /// GPU ran every quad with corners of its own on half the threads. Those
    /// with a round corner have another (fs_dashed_round), so that square
    /// ones, nearly all, keep fs_dashed small. One with a gradient takes the
    /// full shader, as corners do.
    #[test]
    fn dashes_take_their_own_shader_and_corners_keep_fs_exact() {
        let pipe = |q: QuadItem| gradient_pipe(&GradientInstance::of(&q, 1.0));
        let corners = Some(crate::scene::Radii::new([[8.0, 4.0], [8.0, 4.0], [0.0; 2], [0.0; 2]]));
        let dashed = |dash| QuadItem { border_width: 2.0, border_color: GREEN, dash, ..quad(BOXED, GREY) };
        assert_eq!(pipe(QuadItem { corners, ..quad(BOXED, GREY) }), Pipe::Exact);
        assert_eq!(pipe(dashed(Dash::Dashed)), Pipe::Dashed);
        assert_eq!(pipe(dashed(Dash::Dotted)), Pipe::Dashed);
        assert_eq!(pipe(QuadItem { corners, ..dashed(Dash::Dashed) }), Pipe::DashedRound);
        assert_eq!(pipe(QuadItem { radius: 6.0, ..dashed(Dash::Dotted) }), Pipe::DashedRound);
        // A bar: a side's border on its own, no border of its own.
        assert_eq!(pipe(QuadItem { dash: Dash::Dotted, ..quad(BOXED, GREY) }), Pipe::Dashed);
        let gradient = Gradient::new(&[RED, NAVY], None, 90.0);
        assert_eq!(pipe(QuadItem { gradient: gradient.clone(), ..dashed(Dash::Dashed) }), Pipe::GradientFull);
        assert_eq!(pipe(QuadItem { gradient, ..quad(BOXED, GREY) }), Pipe::Gradient);
    }

    /// A dashed border's box is drawn as its part inside, a plain quad's solid
    /// part, and the border round it with fs_dashed, which then shades only
    /// that: the part inside keeps clear of the border, the corners and a pixel
    /// of anti-aliasing, as a plain quad's does. A bar (no border of its own)
    /// and a solid border have none.
    #[test]
    fn a_dashed_boxs_inside_is_drawn_apart() {
        let dashed = |q: QuadItem| dashed_solid(&GradientInstance::of(&q, 1.0));
        let boxed =
            |width, dash| QuadItem { border_width: width, border_color: GREEN, dash, ..quad(BOXED, GREY) };
        // Border 2: inset 3, then whole pixels and one to spare.
        assert_eq!(dashed(boxed(2.0, Dash::Dashed)), Some([24.0, 24.0, 152.0, 112.0]));
        // Round corners of 10 keep it 11 in.
        assert_eq!(
            dashed(QuadItem { radius: 10.0, ..boxed(3.0, Dash::Dotted) }),
            Some([32.0, 32.0, 136.0, 96.0])
        );
        assert_eq!(dashed(QuadItem { dash: Dash::Dashed, ..quad(BOXED, GREY) }), None, "a bar");
        let corners = Some(crate::scene::Radii::new([[8.0, 4.0]; 4]));
        assert_eq!(dashed(QuadItem { corners, ..boxed(2.0, Dash::Solid) }), None, "a solid border");
    }

    /// Drawn apart, a dashed box's inside is the very same pixels as drawn
    /// whole by fs_dashed: square or round, dashes or dots.
    #[test]
    fn a_dashed_box_drawn_apart_looks_the_same() {
        let fill = Rgba([200, 120, 40, 255]);
        let boxes = list(vec![
            quad(Rect { x: 0.0, y: 0.0, w: 200.0, h: 160.0 }, Rgba::BLACK),
            QuadItem {
                border_width: 2.0,
                border_color: GREEN,
                dash: Dash::Dashed,
                ..quad(Rect { x: 10.0, y: 10.0, w: 80.0, h: 60.0 }, fill)
            },
            QuadItem {
                border_width: 3.0,
                border_color: NAVY,
                dash: Dash::Dotted,
                radius: 10.0,
                ..quad(Rect { x: 100.5, y: 80.25, w: 90.0, h: 70.0 }, fill)
            },
        ]);
        let draw = |apart: bool| {
            let mut target =
                crate::headless::Offscreen::new(200, 160, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            target.set_solid_insides(apart);
            let mut pixels = Vec::new();
            target.render(&boxes, 1.0, Rgba::BLACK, None, |row| pixels.extend_from_slice(row)).ok()?;
            Some(pixels)
        };
        let (Some(whole), Some(apart)) = (draw(false), draw(true)) else { return };
        let differ = whole.chunks(4).zip(apart.chunks(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{differ} pixels differ");
    }

    /// A border in dashes or dots is drawn along its middle from the end of
    /// its top-left corner, as simplehtml's CPU painter strokes it: dashes
    /// three widths long with gaps as long, dots a width across, two apart,
    /// the fill (here none) between them.
    #[test]
    fn dashed_and_dotted_borders_follow_the_cpu_painters_pattern() {
        // 4 wide: its middle runs along y 22 from x 22 (the box is at 20, 20).
        let border = |dash| QuadItem {
            color: Rgba::TRANSPARENT,
            border_color: Rgba([255, 255, 255, 255]),
            border_width: 4.0,
            dash,
            ..quad(BOXED, Rgba::TRANSPARENT)
        };
        let Some(img) = on_black(border(Dash::Dashed)) else { return };
        // Dashes over 22..34 and 46..58, a gap between.
        for x in [24, 32, 48] {
            assert!(
                near(img.pixel(x, 22), Rgba([255, 255, 255, 255]), 8),
                "a dash at {x}: {:?}",
                img.pixel(x, 22)
            );
        }
        for x in [36, 42] {
            assert!(near(img.pixel(x, 22), Rgba::BLACK, 8), "a gap at {x}: {:?}", img.pixel(x, 22));
        }
        assert!(near(img.pixel(100, 80), Rgba::BLACK, 0), "nothing inside");
        let Some(img) = on_black(border(Dash::Dotted)) else { return };
        // Dots round x 22, 30, 38; between them, nothing.
        for x in [30, 38] {
            assert!(
                near(img.pixel(x, 22), Rgba([255, 255, 255, 255]), 40),
                "a dot at {x}: {:?}",
                img.pixel(x, 22)
            );
        }
        for x in [34, 42] {
            assert!(near(img.pixel(x, 22), Rgba::BLACK, 8), "between dots at {x}: {:?}", img.pixel(x, 22));
        }
        // A side's bar alone, 4 high along y 20..24: the fill in the same
        // pattern from its start, and it hides nothing under its gaps.
        let white = Rgba([255, 255, 255, 255]);
        let bar = |dash| QuadItem { dash, ..quad(Rect { x: 20.0, y: 20.0, w: 160.0, h: 4.0 }, white) };
        let Some(img) = on_black(bar(Dash::Dashed)) else { return };
        for (x, want) in [(24, white), (30, white), (36, Rgba::BLACK), (42, Rgba::BLACK), (48, white)] {
            assert!(near(img.pixel(x, 22), want, 8), "a dashed bar at {x}: {:?}", img.pixel(x, 22));
        }
        // Only its 4 rows: none in the pixel either side of it.
        for y in [19, 24] {
            assert!(
                near(img.pixel(24, y), Rgba::BLACK, 8),
                "beside a dashed bar at y {y}: {:?}",
                img.pixel(24, y)
            );
        }
        let Some(img) = on_black(bar(Dash::Dotted)) else { return };
        for (x, want) in [(30, white), (38, white), (34, Rgba::BLACK), (42, Rgba::BLACK)] {
            assert!(near(img.pixel(x, 22), want, 40), "a dotted bar at {x}: {:?}", img.pixel(x, 22));
        }
        assert_eq!(
            crate::occlusion::opaque(
                &bar(Dash::Dotted),
                1.0,
                &crate::occlusion::Px::xywh([0.0, 0.0, 200.0, 160.0])
            ),
            [None, None]
        );
        // A solid one still goes to the quads' own pipeline.
        assert!(!super::exact(&border(Dash::Solid)));
        assert!(super::exact(&border(Dash::Dotted)));
    }

    #[test]
    fn a_border_image_has_square_corners_round_a_rounded_fill() {
        // A radius of 50, so the fill's corner is cut deep inside the border, at
        // 11, 11 in, while the border's corner is square.
        let q = bordered(
            BOXED,
            GREY,
            10.0,
            50.0,
            &[RED, RED],
            &[0.0, 1.0],
            BorderMode::Image { slice: Length::px(10.0) },
        );
        let Some(img) = on_black(q) else { return };
        assert!(near(img.pixel(20, 20), RED, 2), "the square corner: {:?}", img.pixel(20, 20));
        assert!(near(img.pixel(179, 139), RED, 2), "{:?}", img.pixel(179, 139));
        assert!(near(img.pixel(31, 31), Rgba::BLACK, 0), "outside the fill's curve: {:?}", img.pixel(31, 31));
        assert!(near(img.pixel(100, 80), GREY, 2), "the fill: {:?}", img.pixel(100, 80));
    }

    #[test]
    fn slices_that_meet_leave_no_edge_pieces() {
        // Sliced 100% across (CSS's default): each corner shows the whole image,
        // and along the edges, between the corners, nothing.
        let q = bordered(
            BOXED,
            GREY,
            10.0,
            0.0,
            &[RED, RED, NAVY, NAVY],
            &[0.0, 0.5, 0.5, 1.0],
            BorderMode::Image { slice: Length::fraction(1.0) },
        );
        let Some(img) = on_black(q) else { return };
        // The top left corner, 10 square, holds all of the image: red on its left
        // half, navy on its right.
        assert!(near(img.pixel(22, 24), RED, 2), "{:?}", img.pixel(22, 24));
        assert!(near(img.pixel(28, 24), NAVY, 2), "{:?}", img.pixel(28, 24));
        // Between the corners, the fill shows where the border would be.
        for (x, y) in [(100, 24), (24, 80), (175, 80), (100, 135)] {
            assert!(near(img.pixel(x, y), GREY, 2), "edge at {x}, {y}: {:?}", img.pixel(x, y));
        }
    }

    #[test]
    fn a_layered_fills_gradient_spans_the_inside_of_the_border() {
        // A fill from red to navy across, inside a 20 wide border: red at the
        // border's inner edge, not 20 px before it, as CSS's padding box has it.
        let fill = Gradient::new(&[RED, NAVY], None, 90.0);
        let q = QuadItem {
            gradient: fill,
            ..bordered(BOXED, RED, 20.0, 0.0, &[GREEN, GREEN], &[0.0, 1.0], BorderMode::Layered)
        };
        let Some(img) = on_black(q) else { return };
        assert!(near(img.pixel(40, 80), RED, 3), "inner left: {:?}", img.pixel(40, 80));
        assert!(near(img.pixel(159, 80), NAVY, 3), "inner right: {:?}", img.pixel(159, 80));
        assert!(near(img.pixel(30, 80), GREEN, 2), "the border: {:?}", img.pixel(30, 80));
        // Rings likewise centre and size on the inside: a circle to the closest
        // side of the 120 by 80 inside reaches 40 (laid out on the whole rect, 60),
        // so 41 to the right of the middle it's at its last colour.
        let ring = Gradient::new(&[RED, NAVY], None, 180.0).map(|g| {
            g.with_shape(GradientShape::Radial {
                circle: true,
                center: [Length::fraction(0.5); 2],
                size: Extent::ClosestSide,
            })
        });
        let q = QuadItem {
            gradient: ring,
            ..bordered(BOXED, RED, 20.0, 0.0, &[GREEN, GREEN], &[0.0, 1.0], BorderMode::Layered)
        };
        let Some(img) = on_black(q) else { return };
        assert!(near(img.pixel(100, 80), RED, 6), "centre: {:?}", img.pixel(100, 80));
        assert!(near(img.pixel(141, 80), NAVY, 3), "41 right: {:?}", img.pixel(141, 80));
        assert!(!near(img.pixel(135, 80), NAVY, 3), "35 right, still on its way: {:?}", img.pixel(135, 80));
    }

    /// A quad in [`BOXED`] with a fill from red to navy across and a border 20
    /// wide of `color`: the inside, its padding box, is x 40 to 160.
    fn gradient_in_border(color: Rgba) -> QuadItem {
        QuadItem {
            gradient: Gradient::new(&[RED, NAVY], None, 90.0),
            border_width: 20.0,
            border_color: color,
            ..quad(BOXED, RED)
        }
    }

    #[test]
    fn a_gradient_under_a_solid_border_spans_the_inside_and_repeats_under_it() {
        let Some(img) = on_black(gradient_in_border(Rgba([0, 0, 0, 0]))) else { return };
        // Red at the border's inner edge and navy at the other, as CSS's padding box.
        assert!(near(img.pixel(40, 80), RED, 3), "inner left: {:?}", img.pixel(40, 80));
        assert!(near(img.pixel(159, 80), NAVY, 3), "inner right: {:?}", img.pixel(159, 80));
        // Under a clear border, the gradient again from the next tile over: 10 px
        // into the left border is 10 px before the inside's right edge, and 10 px
        // into the right border is 10 px into the inside.
        for ((x, y), (tx, ty)) in [((30, 80), (150, 80)), ((170, 80), (50, 80)), ((100, 30), (100, 130))] {
            let (got, want) = (img.pixel(x, y), img.pixel(tx, ty));
            assert!(near(got, Rgba(want), 2), "{x}, {y}: {got:?}, as {tx}, {ty}: {want:?}");
        }
    }

    #[test]
    fn a_solid_border_lies_over_the_gradient_under_it() {
        // Opaque, the border alone.
        let Some(img) = on_black(gradient_in_border(GREEN)) else { return };
        assert!(near(img.pixel(30, 80), GREEN, 2), "opaque: {:?}", img.pixel(30, 80));
        assert!(near(img.pixel(40, 80), RED, 3), "inside: {:?}", img.pixel(40, 80));
        // Half black, half of the gradient under it, which is what x 150 shows.
        let Some(img) = on_black(gradient_in_border(Rgba([0, 0, 0, 128]))) else { return };
        let (got, under) = (img.pixel(30, 80), img.pixel(150, 80));
        let half = |c: u8| (u16::from(c) * 127 / 255) as u8;
        let half = Rgba([half(under[0]), half(under[1]), half(under[2]), 255]);
        assert!(near(got, half, 2), "half black over {under:?}: {got:?}");
    }

    #[test]
    fn a_gradient_with_a_border_takes_the_border_pipeline_tiled() {
        let q = gradient_in_border(Rgba([0, 0, 0, 128]));
        let inst = BorderInstance::tiled(&q, q.gradient.as_ref().unwrap(), 2.0);
        assert_eq!(
            (inst.params, inst.mode),
            ([0.0, 40.0, KIND_LINEAR, KIND_LINEAR], [MODE_TILED, 0.0, 0.0, 0.0])
        );
        // Laid out across the 120 wide inside: 240 physical px long.
        assert_eq!(inst.line[2], 240.0);
        // The border's colours are the fill's with the border over each.
        let under = q.gradient.unwrap().under(Rgba([0, 0, 0, 128]));
        let pack = |c: Rgba| u32::from_le_bytes(c.0);
        assert_eq!(
            inst.border_colors[..2],
            [pack(under.stops(1.0)[0].color), pack(under.stops(1.0)[1].color)]
        );
        assert_ne!(inst.border_colors[0], inst.colors[0]);
        assert_eq!(inst.stops, inst.border_stops);
    }

    #[test]
    fn only_a_quad_with_a_border_takes_the_border_pipeline() {
        let q = bordered(
            BOXED,
            GREY,
            4.0,
            0.0,
            &[RED, NAVY],
            &[0.0, 1.0],
            BorderMode::Image { slice: Length::px(3.0) },
        );
        let inst = BorderInstance::of(&q, q.border_gradient.as_ref().unwrap(), 2.0);
        assert_eq!(
            (inst.params, inst.mode),
            ([0.0, 8.0, KIND_NONE, KIND_LINEAR], [MODE_IMAGE, 6.0, 6.0, 0.0])
        );
        // Colours as their bytes, red lowest; the fill's repeated, being one.
        assert_eq!(inst.colors, [u32::from_le_bytes(GREY.0); MAX_STOPS]);
        assert_eq!(inst.border_colors[0], 0xff28_28dc);
        assert_eq!(std::mem::size_of::<BorderInstance>(), 22 * 16);
    }

    #[test]
    fn frame_stats_count_quad_draws_by_pipeline() {
        let border = bordered(
            BOXED,
            GREY,
            4.0,
            0.0,
            &[RED, NAVY],
            &[0.0, 1.0],
            BorderMode::Image { slice: Length::px(3.0) },
        );
        let quads = vec![
            quad(Rect { x: 200.0, y: 20.0, w: 40.0, h: 40.0 }, GREY),
            gradient(Rect { x: 200.0, y: 80.0, w: 40.0, h: 40.0 }, GREY, NAVY, 90.0),
            border,
        ];
        let Ok(mut t) = Offscreen::new(256, 160, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        t.set_plain_quads(true);
        let stats = t.draw(&list(quads), 1.0, Rgba::BLACK, None).unwrap();
        assert_eq!(stats.pipes, [1, 1, 1]);
    }

    #[test]
    fn a_conic_gradient_turns_clockwise_from_its_angle() {
        // A quarter turn each of red, navy, grey and red again, hard edged,
        // starting a quarter turn round (to the right).
        let rect = Rect { x: 0.0, y: 0.0, w: 128.0, h: 128.0 };
        let at = [0.0, 0.25, 0.25, 0.5, 0.5, 1.0];
        let colors = [RED, RED, NAVY, NAVY, GREY, GREY];
        let shape = GradientShape::Conic { from: 90.0, center: [Length::fraction(0.5); 2] };
        let conic = QuadItem {
            gradient: Gradient::new(&colors, Some(&at), 180.0).map(|g| g.with_shape(shape)),
            ..quad(rect, RED)
        };
        let Some(img) = draw(&list(vec![conic]), 128, 128) else { return };
        // Right of the centre, then clockwise: down, left and up.
        for ((x, y), want) in
            [((64 + 30, 64 + 20), RED), ((64 - 20, 64 + 30), NAVY), ((64 - 30, 64 - 20), GREY)]
        {
            assert!(near(img.pixel(x, y), want, 3), "at {x}, {y}: {:?}", img.pixel(x, y));
        }
        assert!(near(img.pixel(64 + 20, 64 - 30), GREY, 3), "the last quarter: {:?}", img.pixel(84, 34));
        // Repeating: the turn's first half again in its second.
        let half = [0.0, 0.25, 0.25, 0.5];
        let twice = Gradient::new(&[RED, RED, NAVY, NAVY], Some(&half), 180.0).map(|g| {
            g.with_shape(GradientShape::Conic { from: 0.0, center: [Length::fraction(0.5); 2] })
                .with_repeating(true)
        });
        let Some(img) = draw(&list(vec![QuadItem { gradient: twice, ..quad(rect, RED) }]), 128, 128) else {
            return;
        };
        // Up and right, red; down and right, navy; down and left, red again.
        assert!(near(img.pixel(64 + 20, 64 - 30), RED, 3), "{:?}", img.pixel(84, 34));
        assert!(near(img.pixel(64 + 20, 64 + 30), NAVY, 3), "{:?}", img.pixel(84, 94));
        assert!(near(img.pixel(64 - 20, 64 + 30), RED, 3), "{:?}", img.pixel(44, 94));
    }

    #[test]
    fn sixteen_stops_reach_the_gpu_and_each_shades_its_own_band() {
        // Eight hard-edged bands, alternating red and navy: sixteen stops, a pair
        // at each edge.
        let n = MAX_STOPS;
        let colors: Vec<Rgba> = (0..n).map(|i| if (i / 2) % 2 == 0 { RED } else { NAVY }).collect();
        let at: Vec<f32> = (0..n).map(|i| i.div_ceil(2) as f32 / (n / 2) as f32).collect();
        let rect = Rect { x: 0.0, y: 0.0, w: 256.0, h: 8.0 };
        let bands = stops(rect, &colors, Some(&at), 90.0);
        let Some(img) = draw(&list(vec![bands]), 256, 8) else { return };
        // Eight bands 32 px wide, alternating; the last is past the eighth stop.
        for band in 0..8u32 {
            let want = if band % 2 == 0 { RED } else { NAVY };
            let x = band * 32 + 16;
            assert!(near(img.pixel(x, 4), want, 3), "band {band}: {:?}", img.pixel(x, 4));
        }
    }

    #[test]
    fn a_radial_gradient_shades_in_rings_round_its_centre() {
        // A circle 64 across in a 160 by 128 rect: red at the centre, navy halfway
        // out, grey from the ring 64 out on, which is past the closest side.
        let rect = Rect { x: 16.0, y: 0.0, w: 160.0, h: 128.0 };
        let ring =
            radial(rect, &[RED, NAVY, GREY], Some(&[0.0, 0.5, 1.0]), true, [0.5, 0.5], Extent::ClosestSide);
        let screen = Rect { x: 0.0, y: 0.0, w: 192.0, h: 128.0 };
        let Some(img) = draw(&list(vec![quad(screen, Rgba::BLACK), ring]), 192, 128) else { return };
        // The pixel at the centre (96, 64) is shaded at (96.5, 64.5), 0.7 px out:
        // a 45th of the way to navy, which is 4 steps, and the dither.
        assert!(near(img.pixel(96, 64), RED, 6), "centre: {:?}", img.pixel(96, 64));
        // Navy on the ring 32 out, every way round.
        for (x, y) in [(128, 64), (64, 64), (96, 32), (96, 96)] {
            assert!(near(img.pixel(x, y), NAVY, 4), "ring at {x}, {y}: {:?}", img.pixel(x, y));
        }
        // Past the last stop, grey: the corners, and the ends of the rect across.
        for (x, y) in [(17, 1), (174, 126), (20, 64), (172, 64)] {
            assert!(near(img.pixel(x, y), GREY, 2), "outside at {x}, {y}: {:?}", img.pixel(x, y));
        }
        // Between, the same distance out is the same colour: a ring, not a band.
        let diagonal = img.pixel(96 + 17, 64 + 17);
        let across = img.pixel(96 + 24, 64);
        assert!(near(diagonal, Rgba(across), 4), "{diagonal:?} vs {across:?}");
    }

    #[test]
    fn an_ellipse_stretches_its_rings_to_the_box() {
        // The default, farthest-corner: the last colour is reached at the corners.
        let rect = Rect { x: 0.0, y: 0.0, w: 200.0, h: 100.0 };
        let oval = radial(rect, &[RED, NAVY], None, false, [0.5, 0.5], Extent::FarthestCorner);
        let Some(img) = draw(&list(vec![quad(rect, Rgba::BLACK), oval]), 200, 100) else { return };
        // Halfway out to each side is the same colour, though one is twice as far.
        let (side, top) = (img.pixel(100 + 50, 50), img.pixel(100, 50 - 25));
        assert!(near(side, Rgba(top), 4), "{side:?} vs {top:?}");
        assert!(near(img.pixel(1, 1), NAVY, 6), "corner: {:?}", img.pixel(1, 1));
    }

    /// A full-screen opaque radial gradient is drawn by the backdrop's rings, and
    /// looks as the quad shader draws it, within the dither: circles and ellipses,
    /// off centre, a hard stop, at 1x and a fractional scale.
    #[test]
    fn a_full_screen_radial_gradient_draws_as_rings_like_the_quad_shader() {
        let screen = Rect { x: 0.0, y: 0.0, w: 160.0, h: 120.0 };
        let cases = [
            radial(screen, &[RED, NAVY], None, true, [0.5, 0.5], Extent::ClosestSide),
            radial(
                screen,
                &[GREY, RED, NAVY],
                Some(&[0.1, 0.5, 1.0]),
                false,
                [0.3, 0.7],
                Extent::FarthestCorner,
            ),
            radial(
                screen,
                &[GREY, GREY, NAVY, NAVY],
                Some(&[0.0, 0.4, 0.4, 1.0]),
                true,
                [0.8, 0.2],
                Extent::Px(70.0, 70.0),
            ),
        ];
        for scale in [1.0, 1.5] {
            let (w, h) = ((160.0 * scale) as u32, (120.0 * scale) as u32);
            for (n, ring) in cases.iter().enumerate() {
                let rings = list(vec![ring.clone()]);
                assert!(backdrop(&rings, (w, h), scale).is_some(), "the backdrop draws rings");
                // Over a flat backdrop, the same quad goes through quad.wgsl.
                let quad_drawn = list(vec![quad(screen, Rgba::BLACK), ring.clone()]);
                let (Ok(a), Ok(b)) = (
                    crate::headless::render(&rings, 160, 120, scale),
                    crate::headless::render(&quad_drawn, 160, 120, scale),
                ) else {
                    return eprintln!("no GPU adapter: skipped");
                };
                let diffs: Vec<u8> = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y)).collect();
                // Each dithers by up to half a step its own way; the hard stop's
                // ring is a pixel either side where they disagree.
                let far = diffs.iter().filter(|d| **d > 3).count();
                assert!(far * 400 < diffs.len(), "case {n} at {scale}x: {far} channels more than 3 apart");
                let mean = diffs.iter().map(|d| f64::from(*d)).sum::<f64>() / diffs.len() as f64;
                assert!(mean < 1.0, "case {n} at {scale}x: mean difference {mean}");
            }
        }
    }

    /// The backdrop's mesh is kept while it stays the same, and made again when
    /// it changes: a target drawing one backdrop, then others, draws each as a
    /// fresh one would.
    #[test]
    fn a_changed_backdrop_is_drawn_anew() {
        let screen = Rect { x: 0.0, y: 0.0, w: 160.0, h: 120.0 };
        let Ok(mut t) = Offscreen::new(160, 120, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let backdrops = [
            list(vec![radial(screen, &[RED, NAVY], None, true, [0.5, 0.5], Extent::ClosestSide)]),
            list(vec![radial(screen, &[RED, NAVY], None, true, [0.2, 0.5], Extent::ClosestSide)]),
            list(vec![gradient(screen, GREY, NAVY, 90.0)]),
            list(vec![radial(screen, &[RED, NAVY], None, true, [0.5, 0.5], Extent::ClosestSide)]),
        ];
        for (n, l) in backdrops.iter().enumerate() {
            for _ in 0..2 {
                let mut pixels = Vec::new();
                t.render(l, 1.0, Rgba::BLACK, None, |row| pixels.extend_from_slice(row)).unwrap();
                assert!(pixels == draw(l, 160, 120).unwrap().pixels, "backdrop {n}");
            }
        }
    }

    /// A partial frame over a gradient backdrop redraws the damage with the same
    /// gradient, dither and all, so it can't be told from a full frame.
    #[test]
    fn a_partial_frame_redraws_the_gradient_under_the_damage() {
        let (w, h) = (160, 120);
        let screen = Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let at = |x: f32| {
            let window = QuadItem { radius: 6.0, ..quad(Rect { x, y: 30.0, w: 50.0, h: 40.0 }, Rgba::BLACK) };
            list(vec![gradient(screen, GREY, NAVY, 160.0), window])
        };
        let mut target = match Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => t,
            Err(e) => return eprintln!("no GPU adapter: skipped ({e})"),
        };
        let mut frame = |list: &DrawList, damage: Option<&[Rect]>| {
            let mut pixels = Vec::new();
            target.render(list, 1.0, Rgba::BLACK, damage, |row| pixels.extend_from_slice(row)).unwrap();
            pixels
        };
        frame(&at(10.0), None);
        // The window moves right: where it was, and where it is, are damaged.
        let damage = [Rect { x: 8.0, y: 28.0, w: 124.0, h: 44.0 }];
        let partial = frame(&at(80.0), Some(&damage));
        let full = draw(&at(80.0), w, h).unwrap().pixels;
        let differ = partial.chunks(4).zip(full.chunks(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{differ} pixels differ");
    }

    /// Two overlapping windows on a gradient desktop, each a rounded, bordered
    /// frame with panes in it, off the pixel grid, the front one at `x`: what the
    /// occlusion and the plain pipeline have to get right.
    fn windows(x: f32) -> DrawList {
        let screen = Rect { x: 0.0, y: 0.0, w: 200.0, h: 150.0 };
        let window = |x: f32, y: f32, color: Rgba| {
            let frame = Rect { x, y, w: 90.3, h: 70.7 };
            vec![
                // Its shadow, under it: solid black, but never opaque.
                QuadItem {
                    blur: 12.0,
                    radius: 8.0,
                    ..quad(Rect { y: y + 4.0, ..frame }.expand(12.0), Rgba([0, 0, 0, 255]))
                },
                QuadItem { radius: 8.0, border_width: 1.0, border_color: NAVY, ..quad(frame, color) },
                // A title bar, its own corners rounded, and a pane below it.
                QuadItem { radius: 7.0, ..quad(Rect { x: x + 1.0, y: y + 1.0, w: 88.3, h: 15.5 }, GREY) },
                quad(Rect { x: x + 4.25, y: y + 20.4, w: 50.0, h: 44.0 }, Rgba([255, 255, 255, 255])),
                // Clipped by its pane, as a scrolled list's row is.
                QuadItem {
                    clip: Rect { x: x + 4.25, y: y + 20.4, w: 50.0, h: 44.0 },
                    ..quad(Rect { x: x + 30.0, y: y + 50.0, w: 60.0, h: 30.0 }, RED)
                },
                gradient(Rect { x: x + 58.0, y: y + 22.0, w: 28.0, h: 40.0 }, RED, NAVY, 30.0),
                // Rings off centre: the back window's is partly behind the front one.
                radial(
                    Rect { x: x + 36.0, y: y + 24.0, w: 20.0, h: 36.0 },
                    &[GREY, RED, NAVY],
                    None,
                    false,
                    [0.3, 0.7],
                    Extent::FarthestSide,
                ),
                // Translucent: hides nothing, and must show what's beneath.
                quad(Rect { x: x + 40.0, y: y + 10.0, w: 30.0, h: 30.0 }, Rgba([0, 0, 0, 90])),
            ]
        };
        let mut quads = vec![gradient(screen, GREY, NAVY, 160.0)];
        quads.extend(window(20.6, 30.2, Rgba([240, 240, 240, 255])));
        quads.extend(window(x, 52.9, Rgba([250, 245, 235, 255])));
        list(quads)
    }

    #[test]
    fn drawing_only_what_shows_draws_the_same_pixels() {
        let (w, h, scale) = (300, 225, 1.5);
        let target = |occlude: bool, plain: bool| {
            let mut t = Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_occlusion(occlude);
            t.set_plain_quads(plain);
            Some(t)
        };
        let frame = |t: &mut Offscreen, list: &DrawList, damage: Option<&[Rect]>| {
            let mut pixels = Vec::new();
            t.render(list, scale, Rgba::BLACK, damage, |row| pixels.extend_from_slice(row)).unwrap();
            pixels
        };
        let (Some(mut old), Some(mut new)) = (target(false, false), target(true, true)) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let differ = |a: &[u8], b: &[u8]| a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a != b).count();
        // Whole frames.
        let (want, got) = (frame(&mut old, &windows(70.4), None), frame(&mut new, &windows(70.4), None));
        assert_eq!(differ(&want, &got), 0, "whole frame");
        // The front window moves: a partial frame, its damage partly covered.
        // Wide enough for its shadow, which reaches 12 past it and 16 below.
        let damage = [Rect { x: 55.0, y: 40.0, w: 140.0, h: 105.0 }];
        let want = frame(&mut old, &windows(85.1), Some(&damage));
        let got = frame(&mut new, &windows(85.1), Some(&damage));
        assert_eq!(differ(&want, &got), 0, "partial frame");
        // And each change on its own.
        for (occlude, plain) in [(true, false), (false, true)] {
            let mut t = target(occlude, plain).unwrap();
            let got = frame(&mut t, &windows(85.1), None);
            assert_eq!(differ(&want, &got), 0, "occlude {occlude}, plain {plain}");
        }
    }

    /// A texture's pixels, rows packed tight.
    fn read_texture(t: &Offscreen, texture: &wgpu::Texture) -> Vec<u8> {
        let (w, h) = (texture.width(), texture.height());
        let padded =
            (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = t.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(padded * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = t.device().create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            texture.size(),
        );
        t.queue().submit(Some(enc.finish()));
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        t.device().poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        data.chunks(padded as usize).flat_map(|r| r[..(w * 4) as usize].to_vec()).collect()
    }

    /// Drawing a partial frame through aliases, each a render target holding one
    /// rectangle of the frame, puts in each what a whole frame has there: quads,
    /// gradients, text and the background, flat (a clear) or a gradient (the
    /// backdrop, with snow over it or not), at a fractional scale; unbuffered, buffered, and buffered with a
    /// layer drawn straight on. Plain textures stand in for the scanout buffer's
    /// aliases, which only a dma-buf can make.
    #[test]
    fn drawing_through_aliases_draws_what_a_whole_frame_has_there() {
        let (lw, lh, scale) = (200.0, 150.0, 1.5);
        let (w, h) = (300, 225);
        // Three layers: the background and a window, a window with text, and a
        // small panel (the one drawn straight on, buffered).
        let scene = |x: f32, flat: bool| {
            let mut quads = windows(x).layers.remove(0).quads;
            if flat {
                quads[0] = quad(Rect { x: 0.0, y: 0.0, w: lw, h: lh }, GREY);
            }
            let front = quads.split_off(7);
            let r = Rect { x: x + 6.0, y: 74.0, w: 80.0, h: 20.0 };
            let text = TextItem {
                node: 2,
                slot: 0,
                text: "Alias text".into(),
                font: crate::style::Font::default(),
                color: Rgba([10, 10, 10, 255]),
                align: crate::scene::Align::Left,
                icon: None,
                truncate: false,
                highlight: None,
                runs: None,
                stroke: None,
                effects: None,
                fill: None,
                rect: r,
                clip: r,
            };
            let panel = QuadItem { radius: 4.0, ..quad(Rect { x: 150.3, y: 120.6, w: 45.0, h: 25.0 }, RED) };
            DrawList {
                layers: vec![
                    Layer { key: (1, 0), quads, ..Layer::default() },
                    Layer { key: (2, 0), quads: front, texts: vec![text], ..Layer::default() },
                    Layer { key: (3, 0), quads: vec![panel], ..Layer::default() },
                ],
                ..DrawList::default()
            }
        };
        let target = |buffered: bool, direct: bool| {
            let mut t = Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb).ok()?;
            t.set_buffered(buffered);
            t.set_buffering(Buffering {
                opaque: false,
                direct: if direct { vec![3] } else { vec![] },
                ..Buffering::default()
            });
            Some(t)
        };
        if target(false, false).is_none() {
            return eprintln!("no GPU adapter: skipped");
        }
        // Unaligned on purpose: plan() rounds them as the KMS backend does. One
        // holds part of the panel.
        let damage = [[97, 70, 120, 90], [5, 3, 30, 20], [230, 175, 50, 25], [290, 0, 10, 10]];
        let rects = crate::alias::plan(&damage, (w, h)).expect("small");
        assert!(rects.iter().any(|r| r[0] != 0 && r[0] % 16 == 0), "{rects:?}");
        for (buffered, direct) in [(false, false), (true, false), (true, true)] {
            for (flat, snow) in [(false, false), (true, false), (false, true)] {
                let name = format!("buffered {buffered}, direct {direct}, flat {flat}, snow {snow}");
                let mut list = scene(85.1, flat);
                if snow {
                    // Each alias draws only its own flakes, all recorded before
                    // the frame is submitted.
                    list.particles =
                        Some(crate::background::Particles { time: 3.0, per_megapixel: 20_000.0 });
                }
                let mut whole = target(buffered, direct).unwrap();
                let mut pixels = Vec::new();
                whole.render(&list, scale, Rgba::BLACK, None, |row| pixels.extend_from_slice(row)).unwrap();
                let want = Image { width: w, height: h, pixels };
                let mut t = target(buffered, direct).unwrap();
                let textures: Vec<wgpu::Texture> = rects
                    .iter()
                    .map(|r| {
                        t.device().create_texture(&wgpu::TextureDescriptor {
                            label: None,
                            size: wgpu::Extent3d { width: r[2], height: r[3], depth_or_array_layers: 1 },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: wgpu::TextureFormat::Rgba8UnormSrgb,
                            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                            view_formats: &[],
                        })
                    })
                    .collect();
                let views: Vec<wgpu::TextureView> =
                    textures.iter().map(|x| x.create_view(&Default::default())).collect();
                let aliases: Vec<Alias> =
                    rects.iter().zip(&views).map(|(&rect, view)| Alias { rect, view }).collect();
                t.render_aliased(&aliases, (w, h), &list, scale, Rgba::BLACK).unwrap();
                let mut colours = std::collections::HashSet::new();
                for (r, texture) in rects.iter().zip(&textures) {
                    let got = read_texture(&t, texture);
                    let crop =
                        want.crop(Rect { x: r[0] as f32, y: r[1] as f32, w: r[2] as f32, h: r[3] as f32 });
                    let differ = got.chunks(4).zip(crop.pixels.chunks(4)).filter(|(a, b)| a != b).count();
                    assert_eq!(differ, 0, "{name}: {differ} pixels differ in {r:?}");
                    colours.extend(got.chunks(4).map(|p| [p[0], p[1], p[2], p[3]]));
                }
                // Windows, their edges, the panel and the text, not just the background.
                assert!(colours.len() > 50, "{name}: {} colours", colours.len());
                assert!(colours.contains(&[RED.0[0], RED.0[1], RED.0[2], 255]), "{name}: the panel shows");
            }
        }
    }

    /// A night-sky backdrop with snow at `time`, and an opaque window over the
    /// middle third of the screen when `window`.
    fn snowy(time: f32, window: bool) -> DrawList {
        let screen = Rect { x: 0.0, y: 0.0, w: 300.0, h: 200.0 };
        let mut layers = vec![Layer {
            key: (1, 0),
            quads: vec![gradient(screen, NAVY, Rgba([10, 12, 30, 255]), 180.0)],
            ..Layer::default()
        }];
        if window {
            layers.push(Layer {
                key: (2, 0),
                quads: vec![quad(Rect { x: 100.0, y: 0.0, w: 100.0, h: 200.0 }, RED)],
                ..Layer::default()
            });
        }
        DrawList {
            layers,
            particles: Some(crate::background::Particles { time, per_megapixel: 20_000.0 }),
            ..DrawList::default()
        }
    }
    /// How many of `img`'s pixels in columns `xs` are much brighter than the sky.
    fn flakes(img: &Image, xs: std::ops::Range<u32>) -> usize {
        xs.flat_map(|x| (0..img.height).map(move |y| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b, _] = img.pixel(x, y);
                r > 90 && g > 90 && b > 110
            })
            .count()
    }

    #[test]
    fn snow_falls_over_the_backdrop_and_moves_with_time() {
        let Ok(a) = crate::headless::render(&snowy(1.0, false), 300, 200, 1.0) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let without =
            crate::headless::render(&DrawList { particles: None, ..snowy(1.0, false) }, 300, 200, 1.0)
                .unwrap();
        assert_eq!(flakes(&without, 0..300), 0, "the sky alone is dark");
        assert!(flakes(&a, 0..300) > 100, "{} flake pixels", flakes(&a, 0..300));
        let b = crate::headless::render(&snowy(2.0, false), 300, 200, 1.0).unwrap();
        assert_ne!(a.pixels, b.pixels, "a second on, it has moved");
    }

    #[test]
    fn snow_is_hidden_by_windows_over_it() {
        let Ok(img) = crate::headless::render(&snowy(1.0, true), 300, 200, 1.0) else {
            return eprintln!("no GPU adapter: skipped");
        };
        assert!(flakes(&img, 0..100) > 0);
        for y in 0..200 {
            for x in 100..200 {
                assert_eq!(img.pixel(x, y), [RED.0[0], RED.0[1], RED.0[2], 255], "at {x}, {y}");
            }
        }
    }

    /// A window moved over still snow, as in a drag: a partial frame in a few
    /// rectangles draws only the flakes near them, and in one or two draws them all
    /// (cheaper than uploading which); either way, the same pixels as a whole frame,
    /// flakes cut by the damage's edges too. Drawn straight on and buffered, at 1x
    /// and 2x.
    #[test]
    fn a_partial_frame_draws_only_the_snow_in_the_damage() {
        let at = |x: f32| {
            let mut list = snowy(3.0, true);
            list.layers[1].quads[0].rect.x = x;
            list
        };
        let all = u64::from(snowy(3.0, true).particles.unwrap().count(300.0, 200.0));
        // Where the window was and is: 100 to 200, then 110.5 to 210.5; in four
        // rectangles (more than CULL_FROM), or one.
        let strip = |x: f32, y: f32| Rect { x, y, w: 12.0, h: 100.0 };
        let four = [strip(99.5, 0.0), strip(99.5, 100.0), strip(199.5, 0.0), strip(199.5, 100.0)];
        let one = [Rect { x: 99.5, y: 0.0, w: 112.0, h: 200.0 }];
        for (scale, buffered) in [(1.0, false), (2.0, false), (1.0, true), (2.0, true)] {
            let (w, h) = ((300.0 * scale) as u32, (200.0 * scale) as u32);
            let Ok(mut t) = Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) else {
                return eprintln!("no GPU adapter: skipped");
            };
            t.set_buffered(buffered);
            let full = crate::headless::render_as(&at(110.5), 300, 200, scale, buffered).unwrap().pixels;
            for damage in [&four[..], &one[..]] {
                let name = format!("{} rectangles at {scale}x, buffered {buffered}", damage.len());
                let mut frame = |list: &DrawList, damage: Option<&[Rect]>| {
                    let mut pixels = Vec::new();
                    let stats = t
                        .render(list, scale, Rgba::BLACK, damage, |row| pixels.extend_from_slice(row))
                        .unwrap();
                    (pixels, stats)
                };
                frame(&at(100.0), None);
                let (partial, part) = frame(&at(110.5), Some(damage));
                let differ = partial.chunks(4).zip(full.chunks(4)).filter(|(a, b)| a != b).count();
                assert_eq!(differ, 0, "{name}: {differ} pixels differ");
                if damage.len() > 1 {
                    // 8% of the screen: its flakes, and those reaching into it.
                    assert!(
                        part.flakes > 0 && part.flakes * 6 < all,
                        "{name}: {} of {all} flakes",
                        part.flakes
                    );
                } else if buffered {
                    assert_eq!(part.flakes, all, "{name}: all of them, once");
                }
            }
        }
    }

    /// Passes drawing snow may be recorded after one placement and submitted after
    /// the next (each alias's, say, into one encoder): so within a frame a run,
    /// once placed, keeps its place and its flakes.
    #[test]
    fn placed_flakes_stay_put_for_the_rest_of_the_frame() {
        let Ok(t) = Offscreen::new(300, 200, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let (device, queue) = (t.device(), t.queue());
        let mut r = Renderer::new(device, queue, wgpu::TextureFormat::Rgba8UnormSrgb);
        let list = snowy(3.0, false);
        let first = [[0, 0, 40, 40], [100, 0, 40, 40], [200, 100, 40, 40]];
        let second = [[0, 100, 40, 40], [100, 100, 40, 40], [250, 0, 50, 50], [0, 0, 40, 40]];
        for _frame in 0..2 {
            r.begin_frame();
            r.prepare_particles(queue, &list, (300, 200), 1.0);
            r.place_particles(device, queue, &first);
            let placed: Vec<Vec<u32>> = first
                .iter()
                .map(|&x| {
                    r.particle_list[r.particle_run(x).start as usize..][..r.particle_run(x).len()].to_vec()
                })
                .collect();
            assert!(
                placed.iter().all(|p| !p.is_empty() && p.len() < 300),
                "{:?}",
                placed.iter().map(Vec::len).collect::<Vec<_>>()
            );
            r.prepare_particles(queue, &list, (300, 200), 1.0);
            r.place_particles(device, queue, &second);
            for (x, want) in first.iter().zip(&placed) {
                let run = r.particle_run(*x);
                assert_eq!(&r.particle_list[run.start as usize..run.end as usize], &want[..], "{x:?}");
            }
            assert!(second.iter().all(|x| r.particle_run(*x).len() < 300), "the second's are placed too");
            r.end_frame();
        }
    }

    /// The CPU's flake places are the shader's: a frame drawing only the flakes
    /// `flake_box` says meet a rectangle (with no margin) draws every flake pixel
    /// a whole frame has there.
    #[test]
    fn flake_boxes_hold_the_flakes_the_shader_draws() {
        let list = snowy(5.0, false);
        let Ok(img) = crate::headless::render(&list, 300, 200, 1.0) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let sky =
            crate::headless::render(&DrawList { particles: None, ..list.clone() }, 300, 200, 1.0).unwrap();
        let p = list.particles.unwrap();
        let time = p.time.rem_euclid(crate::background::PARTICLE_PERIOD);
        let boxes: Vec<[f32; 4]> = (0..p.count(300.0, 200.0))
            .map(|i| crate::background::flake_box(i, time, 1.0, (300.0, 200.0)))
            .collect();
        let mut lit = 0;
        for y in 0..200 {
            for x in 0..300 {
                if img.pixel(x, y) == sky.pixel(x, y) {
                    continue;
                }
                lit += 1;
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                assert!(
                    boxes.iter().any(|[l, t, r, b]| px > *l && px < *r && py > *t && py < *b),
                    "a flake pixel at {x}, {y} that no box holds"
                );
            }
        }
        assert!(lit > 1000, "{lit} flake pixels");
    }

    #[test]
    fn buffered_snow_looks_the_same() {
        let list = snowy(3.0, true);
        let Ok(direct) = crate::headless::render_as(&list, 300, 200, 2.0, false) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let buffered = crate::headless::render_as(&list, 300, 200, 2.0, true).unwrap();
        let off = direct.pixels.iter().zip(&buffered.pixels).filter(|(a, b)| a.abs_diff(**b) > 2).count();
        assert_eq!(off, 0, "{off} channels differ");
    }

    #[test]
    fn hidden_quads_and_backdrop_are_not_shaded() {
        let (w, h) = (200, 150);
        let Ok(mut t) = Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let shaded =
            |t: &mut Offscreen| t.render(&windows(70.0), 1.0, Rgba::BLACK, None, |_| {}).unwrap().shaded;
        let culled = shaded(&mut t);
        t.set_occlusion(false);
        let whole = shaded(&mut t);
        // Everything once, at least; the windows' backgrounds and the backdrop
        // under them no more than they show.
        assert!(culled >= u64::from(w * h), "{culled}");
        assert!(culled * 10 < whole * 8, "{culled} shaded, {whole} before");
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;

    fn item(rect: Rect, clip: Rect) -> TextItem {
        TextItem {
            node: 1,
            slot: 0,
            text: "Grace".into(),
            font: crate::style::Font::default(),
            color: Rgba::TRANSPARENT,
            align: crate::scene::Align::Left,
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect,
            clip,
        }
    }

    #[test]
    fn unwrapped_text_is_bounded_by_its_clip_not_its_zero_width() {
        // A single-line text field's text: no width (it doesn't wrap), clipped
        // to the field. It used to clip to nothing, so fields drew no text.
        let field = Rect { x: 84.0, y: 576.0, w: 472.0, h: 24.0 };
        let b = text_bounds(&item(Rect { x: 84.0, y: 579.0, w: 0.0, h: 19.0 }, field));
        assert_eq!(b, Rect { x: 84.0, y: 579.0, w: 472.0, h: 19.0 });
        // Wrapped text keeps to its own rect.
        let b = text_bounds(&item(Rect { x: 90.0, y: 579.0, w: 100.0, h: 19.0 }, field));
        assert_eq!(b, Rect { x: 90.0, y: 579.0, w: 100.0, h: 19.0 });
    }

    /// Drawn on the GPU when there is one (skipped without): a long text scrolled
    /// to a paragraph looks exactly like the text from that paragraph on, drawn
    /// unscrolled. So drawing from the top of what shows puts every row where a
    /// whole-text layout would.
    #[test]
    fn a_scrolled_long_text_draws_what_shows_where_it_belongs() {
        use crate::scene::{DrawList, Layer};
        let paras: Vec<String> =
            (0..400).map(|i| format!("Paragraph {i}, short enough not to wrap")).collect();
        let row = crate::style::Font::default().size * 1.3;
        let clip = Rect { x: 10.0, y: 10.0, w: 300.0, h: 200.0 };
        let draw = |node: NodeId, text: String, scrolled: f32| {
            let item = TextItem {
                node,
                text,
                color: Rgba([255, 255, 255, 255]),
                rect: Rect { x: 10.0, y: 10.0 - scrolled, w: 300.0, h: 200.0 + scrolled },
                ..item(clip, clip)
            };
            let list = DrawList {
                layers: vec![Layer { key: (1, 0), texts: vec![item], ..Layer::default() }],
                ..DrawList::default()
            };
            crate::headless::render(&list, 320, 220, 1.0)
        };
        let Ok(scrolled) = draw(1, paras.join("\n"), 250.0 * row) else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        let from_there = draw(2, paras[250..].join("\n"), 0.0).unwrap();
        let inked = scrolled.pixels.chunks(4).filter(|p| p[..3] != [0, 0, 0]).count();
        assert!(inked > 1000, "text is drawn: {inked} pixels");
        let differ =
            scrolled.pixels.chunks(4).zip(from_there.pixels.chunks(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differ, 0, "{differ} pixels differ");
    }

    /// On the GPU when there is one: a stroke goes round each glyph, over its
    /// fill, at small sizes too (drawn from curves, as glyphon draws none), and
    /// alone when the fill is transparent; turned, it stays round the glyphs.
    #[test]
    fn stroked_text_draws_an_outline_round_each_glyph() {
        use crate::scene::{DrawList, Layer};
        let red = Rgba([255, 0, 0, 255]);
        let shoot = |size: f32, fill: Rgba, turned: bool| {
            let clip = Rect { x: 0.0, y: 0.0, w: 400.0, h: 160.0 };
            let width = size / 20.0;
            let style = crate::paths::Stroke { width, join: kurbo::Join::Round, ..Default::default() };
            let item = TextItem {
                text: "OHO".into(),
                font: crate::style::Font { size, ..Default::default() },
                color: fill,
                stroke: Some((red, std::sync::Arc::new(style))),
                ..item(Rect { x: 20.0, y: 20.0, w: 360.0, h: 120.0 }, clip)
            };
            let transform = turned.then(|| crate::transform::Affine::rotate(8.0));
            let list = DrawList {
                layers: vec![Layer { key: (1, 0), texts: vec![item], transform, ..Layer::default() }],
                ..DrawList::default()
            };
            crate::headless::render(&list, 400, 160, 1.0)
        };
        let count =
            |p: &[u8], f: &dyn Fn(u8, u8, u8) -> bool| p.chunks(4).filter(|c| f(c[0], c[1], c[2])).count();
        let is_red = |r: u8, g: u8, b: u8| r > 200 && g < 60 && b < 60;
        let is_white = |r: u8, g: u8, b: u8| r > 200 && g > 200 && b > 200;
        for (size, turned) in [(80.0, false), (30.0, false), (80.0, true)] {
            let Ok(both) = shoot(size, Rgba([255, 255, 255, 255]), turned) else {
                eprintln!("no GPU adapter: skipped");
                return;
            };
            let (r, w) = (count(&both.pixels, &is_red), count(&both.pixels, &is_white));
            assert!(r > 100 && w > 10, "at {size} turned {turned}: {r} red, {w} white");
            let outline = shoot(size, Rgba::TRANSPARENT, turned).unwrap();
            let (r2, w2) = (count(&outline.pixels, &is_red), count(&outline.pixels, &is_white));
            assert_eq!(w2, 0, "at {size}: outlined only");
            // The same outline, give or take where the fill covered its inner half.
            assert!(r2 >= r && r2 < r * 3, "at {size}: {r2} red alone against {r} over the fill");
        }
    }

    /// On the GPU when there is one: a gradient fills text's glyphs across its
    /// box, red at the left to blue at the right, through the glyph atlas
    /// (small), from curves (large) and inside a transform; its outline stays
    /// its own colour, and an opaque colour covers the gradient.
    #[test]
    fn a_gradient_fills_texts_glyphs_across_its_box() {
        use crate::scene::{DrawList, Effects, Layer, TextFill};
        let (red, blue, green) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]), Rgba([0, 255, 0, 255]));
        let clip = Rect { x: 0.0, y: 0.0, w: 400.0, h: 160.0 };
        let shoot = |size: f32, color: Rgba, outline: bool, turned: bool| {
            let rect = Rect { x: 20.0, y: 20.0, w: 360.0, h: 120.0 };
            let gradient = Gradient::new(&[red, blue], None, 90.0).unwrap();
            let effects = outline
                .then(|| std::sync::Arc::new(Effects { outlines: vec![(green, 3.0)], shadows: Vec::new() }));
            let item = TextItem {
                // About as wide as the box.
                text: "H".repeat((300.0 / (size * 0.75)) as usize),
                font: crate::style::Font { size, ..Default::default() },
                color,
                effects,
                fill: Some(std::sync::Arc::new(TextFill { gradient, rect })),
                ..item(rect, clip)
            };
            let transform = turned.then(|| crate::transform::Affine::rotate(4.0));
            let list = DrawList {
                layers: vec![Layer { key: (1, 0), texts: vec![item], transform, ..Layer::default() }],
                ..DrawList::default()
            };
            crate::headless::render(&list, 400, 160, 1.0)
        };
        // Red and blue in each third across: the left's, the right's.
        let thirds = |img: &crate::headless::Image| {
            let mut sums = [[0u64; 3]; 3];
            for (i, c) in img.pixels.chunks(4).enumerate() {
                let third = (i as u32 % img.width * 3 / img.width) as usize;
                for k in 0..3 {
                    sums[third][k] += c[k] as u64;
                }
            }
            sums
        };
        for (size, turned) in [(24.0, false), (80.0, false), (24.0, true)] {
            let Ok(img) = shoot(size, Rgba::TRANSPARENT, false, turned) else {
                eprintln!("no GPU adapter: skipped");
                return;
            };
            let [left, _, right] = thirds(&img);
            assert!(left[0] > 1000 && left[0] > left[2] * 2, "at {size}, turned {turned}: left {left:?}");
            assert!(
                right[2] > 1000 && right[2] > right[0] * 2,
                "at {size}, turned {turned}: right {right:?}"
            );
            // With an outline round it: still green, the glyphs' insides still
            // the gradient.
            let outlined = shoot(size, Rgba::TRANSPARENT, true, turned).unwrap();
            let [left, _, right] = thirds(&outlined);
            assert!(left[1] > 1000 && right[1] > 1000, "at {size}: the outline is green");
            assert!(left[0] > left[2] * 2 && right[2] > right[0] * 2, "at {size}: {left:?} {right:?}");
            // Opaque white over the gradient: grey at most, no colour.
            let covered = shoot(size, Rgba([255, 255, 255, 255]), false, turned).unwrap();
            assert!(
                covered.pixels.chunks(4).all(|c| c[0].abs_diff(c[2]) < 8),
                "at {size}: white covers the gradient"
            );
        }
    }

    /// On the GPU when there is one: rich text draws each run in its own
    /// colour, through the glyph atlas when small and from curves when a run
    /// is large, and the large run makes its row taller.
    /// The box round the pixels `f` picks: min x, min y, max x, max y.
    fn bbox(img: &crate::headless::Image, f: impl Fn(&[u8]) -> bool) -> Option<[u32; 4]> {
        let mut b: Option<[u32; 4]> = None;
        for (i, c) in img.pixels.chunks(4).enumerate() {
            if f(c) {
                let (x, y) = (i as u32 % img.width, i as u32 / img.width);
                b = Some(b.map_or([x, y, x, y], |b| [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]));
            }
        }
        b
    }

    /// Text on black, with these effects, and a path square, both at 1x.
    fn effects_shot(fill: Rgba, fx: crate::scene::Effects) -> Result<crate::headless::Image, String> {
        use crate::scene::{DrawList, Layer};
        let clip = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        let bg = QuadItem {
            rect: clip,
            color: Rgba([0, 0, 0, 255]),
            border_color: Rgba::TRANSPARENT,
            border_width: 0.0,
            radius: 0.0,
            clip: Rect::INFINITE,
            gradient: None,
            blur: 0.0,
            border_gradient: None,
            square: 0,
            inset: None,
            corners: None,
            dash: crate::scene::Dash::Solid,
        };
        let text = TextItem {
            text: "HOH".into(),
            font: crate::style::Font { size: 80.0, ..Default::default() },
            color: fill,
            effects: Some(std::sync::Arc::new(fx)),
            ..item(Rect { x: 60.0, y: 40.0, w: 300.0, h: 120.0 }, clip)
        };
        let list = DrawList {
            layers: vec![Layer { key: (1, 0), quads: vec![bg], texts: vec![text], ..Layer::default() }],
            ..DrawList::default()
        };
        crate::headless::render(&list, 400, 200, 1.0)
    }

    /// On the GPU when there is one: outlines ring the glyphs behind them,
    /// each reaching its own width past the one inside, and a hard shadow is
    /// the glyphs and outlines moved.
    #[test]
    fn outlines_ring_text_behind_it_and_a_hard_shadow_moves_them() {
        use crate::scene::{Effects, Shadow};
        let (white, red, blue, green) = (
            Rgba([255, 255, 255, 255]),
            Rgba([255, 0, 0, 255]),
            Rgba([0, 0, 255, 255]),
            Rgba([0, 255, 0, 255]),
        );
        let fx = Effects { outlines: vec![(red, 4.0), (blue, 10.0)], shadows: vec![] };
        let Ok(img) = effects_shot(white, fx) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let is = |want: [u8; 3]| move |c: &[u8]| want.iter().zip(c).all(|(w, c)| w.abs_diff(*c) < 40);
        let w = bbox(&img, is([255, 255, 255])).expect("the fill");
        let r = bbox(&img, is([255, 0, 0])).expect("the inner outline");
        let b = bbox(&img, is([0, 0, 255])).expect("the outer outline");
        let near = |a: i64, want: i64| (a - want).abs() <= 2;
        for k in 0..4 {
            let out = if k < 2 { -1 } else { 1 };
            let (w, r, b) = (i64::from(w[k]), i64::from(r[k]), i64::from(b[k]));
            assert!(near(r, w + 4 * out) && near(b, w + 10 * out), "side {k}: fill {w}, red {r}, blue {b}");
        }
        let shadow = Shadow { dx: 12.0, dy: 6.0, blur: 0.0, spread: 0.0, color: green };
        let moved =
            effects_shot(white, Effects { outlines: vec![(red, 4.0)], shadows: vec![shadow] }).unwrap();
        let g = bbox(&moved, is([0, 255, 0])).expect("the shadow");
        // The shadow is the outlined glyphs moved: its far sides are moved out.
        assert!(
            near(i64::from(g[2]), i64::from(r[2]) + 12) && near(i64::from(g[3]), i64::from(r[3]) + 6),
            "{g:?} {r:?}"
        );
    }

    /// On the GPU when there is one: a blurred shadow fades out about its blur
    /// past the glyphs, every way, corners too, and is soft all over its edge.
    #[test]
    fn a_blurred_shadow_fades_out_its_blur_past_the_glyphs() {
        use crate::scene::{Effects, Shadow};
        let shadow = |blur| Effects {
            outlines: vec![],
            shadows: vec![Shadow { dx: 0.0, dy: 0.0, blur, spread: 0.0, color: Rgba([255, 255, 255, 255]) }],
        };
        let Ok(hard) = effects_shot(Rgba::TRANSPARENT, shadow(0.0)) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let soft = effects_shot(Rgba::TRANSPARENT, shadow(10.0)).unwrap();
        let lit = |c: &[u8]| c[0] > 2;
        let (h, s) = (bbox(&hard, lit).unwrap(), bbox(&soft, lit).unwrap());
        for k in 0..4 {
            let grew = (i64::from(s[k]) - i64::from(h[k])).abs();
            assert!((7..=11).contains(&grew), "side {k}: hard {h:?}, soft {s:?}");
        }
        // Soft: far more partly lit pixels than the hard edge's few.
        let partial =
            |img: &crate::headless::Image| img.pixels.chunks(4).filter(|c| c[0] > 10 && c[0] < 245).count();
        assert!(partial(&soft) > partial(&hard) * 5, "{} soft, {} hard", partial(&soft), partial(&hard));
        // Corners fade too (a blur along rows and columns alone leaves them
        // dark): a pixel diagonally off the first H's top left lights a little.
        let at = |x: u32, y: u32| soft.pixels[((y * soft.width + x) * 4) as usize];
        let corner = at(h[0] - 4, h[1] - 4);
        assert!(corner > 5, "{corner}");
    }

    /// On the GPU when there is one: a path grown by its spread reaches that
    /// far round it, and blurred, its blur further, in path units however
    /// it's scaled.
    #[test]
    fn a_path_spread_and_blurred_reaches_round_it_in_path_units() {
        use crate::scene::{DrawList, Layer, Paint, PathItem};
        let shot = |paint: Paint| {
            let clip = Rect { x: 0.0, y: 0.0, w: 300.0, h: 300.0 };
            let p = PathItem {
                node: 2,
                geometry: crate::paths::inline("M0 0 H50 V50 H0 Z").unwrap(),
                origin: (100.0, 100.0),
                scale: 2.0,
                color: Rgba([255, 255, 255, 255]),
                gradient: None,
                paint,
                rect: Rect { x: 40.0, y: 40.0, w: 220.0, h: 220.0 },
                clip,
            };
            let list = DrawList {
                layers: vec![Layer { key: (1, 0), paths: vec![p], ..Layer::default() }],
                ..DrawList::default()
            };
            crate::headless::render(&list, 300, 300, 1.0)
        };
        let Ok(hard) = shot(Paint::Spread { by: 10.0, even_odd: false, blur: 0.0 }) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let lit = |c: &[u8]| c[3] > 2 && c[0] > 2;
        // 50 units square at 2 px a unit from (100, 100), grown 10 units: 20 px.
        let b = bbox(&hard, lit).unwrap();
        assert!(b.iter().zip([80, 80, 219, 219]).all(|(a, w)| a.abs_diff(w) <= 1), "{b:?}");
        let soft = shot(Paint::Spread { by: 10.0, even_odd: false, blur: 5.0 }).unwrap();
        let s = bbox(&soft, lit).unwrap();
        assert!(s.iter().zip([70, 70, 229, 229]).all(|(a, w)| a.abs_diff(w) <= 2), "{s:?}");
    }

    #[test]
    fn rich_text_draws_each_run_in_its_colour_and_size() {
        use crate::scene::{DrawList, Layer};
        let runs = |big: f32| {
            crate::rich::parse(
                &serde_json::json!([
                    {"text": "RRRR ", "color": "#ff0000"},
                    {"text": "BBBB", "color": "#0000ff", "size": big}
                ]),
                Rgba::parse,
            )
            .unwrap()
        };
        let draw = |big: f32| {
            let (text, runs) = runs(big);
            let clip = Rect { x: 0.0, y: 0.0, w: 1200.0, h: 360.0 };
            let item =
                TextItem { text, runs: Some(runs), color: Rgba([255, 255, 255, 255]), ..item(clip, clip) };
            let list = DrawList {
                layers: vec![Layer { key: (1, 0), texts: vec![item], ..Layer::default() }],
                ..DrawList::default()
            };
            crate::headless::render(&list, 1200, 360, 1.0)
        };
        let large = crate::curves::THRESHOLD;
        for big in [20.0, large] {
            let Ok(shot) = draw(big) else {
                eprintln!("no GPU adapter: skipped");
                return;
            };
            let px = |p: &[u8]| (p[0], p[1], p[2]);
            let red = shot
                .pixels
                .chunks(4)
                .filter(|p| {
                    let (r, g, b) = px(p);
                    r > 150 && g < 60 && b < 60
                })
                .count();
            let blue = shot
                .pixels
                .chunks(4)
                .filter(|p| {
                    let (r, g, b) = px(p);
                    b > 150 && r < 60 && g < 60
                })
                .count();
            let white = shot.pixels.chunks(4).filter(|p| px(p) == (255, 255, 255)).count();
            assert!(red > 20 && blue > 20, "at {big}: {red} red and {blue} blue pixels");
            assert_eq!(white, 0, "at {big}: nothing in the label's own colour");
            // The blue run is far bigger at the threshold, so it inks far more than the red.
            if big == large {
                assert!(blue > red * 4, "{blue} blue against {red} red");
            }
        }
    }
}

#[cfg(test)]
mod solid_tests {
    use super::*;

    fn instance(rect: [f32; 4], params: [f32; 4]) -> QuadInstance {
        QuadInstance { rect, color: [1.0; 4], border_color: [0.0; 4], params, clip: rect }
    }

    #[test]
    fn a_quads_solid_part_keeps_clear_of_its_corners_border_and_edge() {
        // Radius 6, border 2: inset 7, then whole pixels and one to spare.
        let q = instance([10.5, 20.25, 100.0, 50.0], [6.0, 2.0, 0.0, 0.0]);
        assert_eq!(solid_part(&q), Some([19.0, 29.0, 83.0, 33.0]));
        // Square corners' bits don't make the radius bigger.
        let q = instance([0.0, 0.0, 100.0, 50.0], [4.0 + 3.0 * CORNER_UNIT, 0.0, 0.0, 0.0]);
        assert_eq!(solid_part(&q), Some([6.0, 6.0, 88.0, 38.0]));
        assert_eq!(solid_part(&instance([0.0, 0.0, 100.0, 50.0], [0.0, 0.0, 8.0, 0.0])), None, "a shadow");
        assert_eq!(solid_part(&instance([0.0, 0.0, 11.0, 50.0], [0.0; 4])), None, "too narrow");
    }

    #[test]
    fn a_piece_splits_into_its_solid_part_and_the_bands_round_it() {
        let parts = split_solid([0.0, 0.0, 100.0, 50.0], Some([10.0, 10.0, 80.0, 30.0]));
        assert_eq!(
            parts,
            vec![
                ([10.0, 10.0, 80.0, 30.0], true),
                ([0.0, 0.0, 100.0, 10.0], false),
                ([0.0, 40.0, 100.0, 10.0], false),
                ([0.0, 10.0, 10.0, 30.0], false),
                ([90.0, 10.0, 10.0, 30.0], false),
            ]
        );
        let area: f32 = parts.iter().map(|(r, _)| r[2] * r[3]).sum();
        assert_eq!(area, 100.0 * 50.0, "the parts cover the piece once");
        // A piece inside the solid part is all solid; one beside it, none.
        assert_eq!(
            split_solid([20.0, 15.0, 30.0, 20.0], Some([10.0, 10.0, 80.0, 30.0])),
            vec![([20.0, 15.0, 30.0, 20.0], true)]
        );
        assert_eq!(
            split_solid([0.0, 0.0, 9.0, 50.0], Some([10.0, 10.0, 80.0, 30.0])),
            vec![([0.0, 0.0, 9.0, 50.0], false)]
        );
    }
}

#[cfg(test)]
mod culling_tests {
    use super::*;
    use crate::headless::Offscreen;
    use crate::scene::Layer;

    fn quad(rect: Rect, color: Rgba) -> QuadItem {
        QuadItem {
            rect,
            color,
            border_color: color,
            border_width: 0.0,
            radius: 0.0,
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

    fn text(node: NodeId, rect: Rect, s: String) -> TextItem {
        TextItem {
            node,
            slot: 0,
            text: s,
            font: crate::style::Font::default(),
            color: Rgba([20, 20, 20, 255]),
            align: crate::scene::Align::Left,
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

    /// A grid of `n` small cards on one layer, each a quad with a label: a busy
    /// window, as damage culling sees it.
    fn cards(n: usize) -> DrawList {
        let mut quads = vec![quad(Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 }, Rgba([230, 235, 240, 255]))];
        let mut texts = Vec::new();
        for i in 0..n {
            let r =
                Rect { x: 10.0 + (i % 8) as f32 * 48.0, y: 10.0 + (i / 8) as f32 * 36.0, w: 44.0, h: 32.0 };
            quads.push(QuadItem { radius: 4.0, ..quad(r, Rgba([255, 255, 255, 255])) });
            texts.push(text(
                i as NodeId + 10,
                Rect { x: r.x + 4.0, y: r.y + 8.0, w: 36.0, h: 16.0 },
                format!("C{i}"),
            ));
        }
        DrawList {
            layers: vec![Layer { key: (1, 0), quads, texts, ..Layer::default() }],
            ..DrawList::default()
        }
    }

    fn frame(t: &mut Offscreen, list: &DrawList, damage: Option<&[Rect]>) -> (Vec<u8>, FrameStats) {
        let mut pixels = Vec::new();
        let stats = t.render(list, 1.0, Rgba::BLACK, damage, |row| pixels.extend_from_slice(row)).unwrap();
        (pixels, stats)
    }

    /// How far two frames `width` pixels wide are apart.
    #[derive(Debug, Default, PartialEq)]
    struct Apart {
        /// Pixels that aren't the same.
        pixels: usize,
        /// The most any channel of any pixel is off by, of 255.
        worst: u8,
        /// The first pixel that far off (x, y), and its colour in each frame.
        at: Option<([usize; 2], [u8; 4], [u8; 4])>,
    }

    fn apart(got: &[u8], want: &[u8], width: usize) -> Apart {
        assert_eq!(got.len(), want.len());
        let mut out = Apart::default();
        for (i, (g, w)) in got.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0).enumerate() {
            let off = g.iter().zip(w).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            out.pixels += usize::from(off > 0);
            if off > out.worst {
                out.worst = off;
                out.at = Some(([i % width, i / width], *g, *w));
            }
        }
        out
    }

    fn assert_same(got: &[u8], want: &[u8], width: usize) {
        let apart = apart(got, want, width);
        assert_eq!(apart.pixels, 0, "{apart:?}");
    }

    /// The same but for rounding: no channel off by more than one step of 255.
    ///
    /// For text straight on a flat background. A whole frame clears to the
    /// background's colour and a partial one paints it with the backdrop's shader.
    /// On the Pi 4's GPU (V3D) glyphs' soft edges, blended over the two, come out a
    /// step apart here and there. It isn't the damage's edge cutting glyphs: a
    /// partial frame of the whole screen has it too, and text on a quad, which both
    /// frames paint, has none of it (#297).
    fn assert_same_but_rounding(got: &[u8], want: &[u8], width: usize) {
        let apart = apart(got, want, width);
        assert!(apart.worst <= 1, "{apart:?}");
    }

    /// A small damage over a busy layer draws only what overlaps it, and the
    /// same pixels as a whole frame.
    #[test]
    fn a_small_damage_draws_only_what_it_overlaps() {
        let Ok(mut t) = Offscreen::new(400, 300, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let list = cards(64);
        let (_, whole) = frame(&mut t, &list, None);
        assert_eq!((whole.quads, whole.texts), (64, 64));
        // Over one card, partly over its neighbour to the right.
        let damage = [Rect { x: 60.0, y: 50.0, w: 20.0, h: 10.0 }];
        let (got, stats) = frame(&mut t, &list, Some(&damage));
        assert!(stats.quads <= 3 && stats.texts <= 2, "{stats:?}");
        let mut fresh = Offscreen::new(400, 300, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        let (want, _) = frame(&mut fresh, &list, None);
        assert_same(&got, &want, 400);
    }

    /// Text under an opaque window in front isn't prepared; text only partly under
    /// it is, and the frame is the same either way.
    #[test]
    fn text_hidden_by_a_window_in_front_is_not_drawn() {
        let Ok(mut t) = Offscreen::new(300, 200, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let back = |node: NodeId, x: f32| text(node, Rect { x, y: 50.0, w: 80.0, h: 20.0 }, "Behind".into());
        let list = DrawList {
            layers: vec![
                Layer {
                    key: (1, 0),
                    quads: vec![quad(
                        Rect { x: 0.0, y: 0.0, w: 300.0, h: 200.0 },
                        Rgba([240, 240, 240, 255]),
                    )],
                    // Wholly under the window in front, and half out from under it.
                    texts: vec![back(1, 40.0), back(2, 170.0)],
                    ..Layer::default()
                },
                Layer {
                    key: (2, 0),
                    quads: vec![quad(
                        Rect { x: 20.0, y: 30.0, w: 170.0, h: 100.0 },
                        Rgba([200, 210, 230, 255]),
                    )],
                    ..Layer::default()
                },
            ],
            ..DrawList::default()
        };
        let (want, whole) = frame(&mut t, &list, None);
        assert_eq!(whole.texts, 1, "only the text half out from under the window");
        let damage = [Rect { x: 30.0, y: 40.0, w: 200.0, h: 40.0 }];
        let (got, partial) = frame(&mut t, &list, Some(&damage));
        assert_eq!(partial.texts, 1);
        assert_same_but_rounding(&got, &want, 300);
        let inked = want.chunks(4).filter(|p| p[0] < 128).count();
        assert!(inked > 20, "the uncovered text shows: {inked}");
    }

    /// A long wrapped text, part of it damaged: the damage, laid out on its own,
    /// draws what the whole frame has there.
    #[test]
    fn damage_across_a_long_text_draws_what_a_whole_frame_has() {
        let Ok(mut t) = Offscreen::new(320, 240, wgpu::TextureFormat::Rgba8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let words: Vec<String> = (0..300).map(|i| format!("word{i}")).collect();
        let body = Rect { x: 8.0, y: 8.0, w: 300.0, h: 224.0 };
        let list = |s: &str| DrawList {
            layers: vec![Layer {
                key: (1, 0),
                quads: vec![quad(Rect { x: 0.0, y: 0.0, w: 320.0, h: 240.0 }, Rgba([250, 250, 250, 255]))],
                texts: vec![text(1, body, s.into())],
                ..Layer::default()
            }],
            ..DrawList::default()
        };
        let all = words.join(" ");
        frame(&mut t, &list(&all), None);
        // Two bands through the middle of the paragraph, one cutting lines in half.
        let damage =
            [Rect { x: 40.0, y: 70.0, w: 200.0, h: 25.0 }, Rect { x: 0.0, y: 151.5, w: 320.0, h: 9.0 }];
        let (got, _) = frame(&mut t, &list(&all), Some(&damage));
        let mut fresh = Offscreen::new(320, 240, wgpu::TextureFormat::Rgba8UnormSrgb).unwrap();
        let (want, _) = frame(&mut fresh, &list(&all), None);
        let inked = want.chunks(4).filter(|p| p[0] < 128).count();
        assert!(inked > 1000, "the text is drawn: {inked}");
        assert_same_but_rounding(&got, &want, 320);
    }
}
