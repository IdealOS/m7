//! Curves that stay the same, drawn once and kept.
//!
//! The curve shader ([`crate::curves`]) works out every pixel's coverage again each
//! frame, which on a Pi 4 makes a screen of it many times dearer than the glyph
//! atlas. So a path or a glyph drawn the same way twice is drawn into a cell of an
//! atlas, by the same shader, and copied from there until it's scaled or turned.
//!
//! - A cell is of an outline at a size, turn and place within a pixel, not of a
//!   node: moving by whole pixels, or drawing the same letter again, uses the same
//!   one. A plain colour isn't part of it, so changing that doesn't redraw it.
//! - The first time is always by curves: zooming gives everything a new size every
//!   frame, which would fill the atlas with cells used once.
//! - Nor is anything kept or copied while its layer moves by parts of a pixel, as a
//!   canvas panned by a trackpad does, or zooms: every letter is new each frame, and
//!   the few that match another's place by chance aren't worth switching for.
//! - While a canvas is zoomed ([`crate::scene::Layer::zooming`]) its curves are
//!   copied from the cells there are, scaled: soft for as long as it moves, then
//!   drawn sharp over a few frames when it stops. A cell scaled past twice or half is drawn again on
//!   the way, a part of a frame's worth at a time.
//! - Its pixels are the ones the shader would have drawn: the cell is recorded
//!   through the layer's own globals, with the viewport moved by whole pixels.

use crate::gpu_work;
use std::collections::HashMap as Map;
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};

use bytemuck::{Pod, Zeroable};

use crate::curves::{CurveInstance, CurveKey};
use crate::transform::Affine;

/// Every curve in a frame is looked up, thousands of them, and nobody picks their
/// keys to clash, so by a quick hash: each word mixed in by a multiply.
#[derive(Default)]
struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        for c in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..c.len()].copy_from_slice(c);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_u64(v.into());
    }

    fn write_u16(&mut self, v: u16) {
        self.write_u64(v.into());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_u64(v.into());
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
}

type HashMap<K, V> = Map<K, V, BuildHasherDefault<Quick>>;

/// The atlas's side, in texels: it starts small and grows once if it fills.
const SIDES: [u32; 2] = [1024, 2048];
/// Cells recorded in a frame at most: each is a draw call, so a canvas of
/// thousands of shapes is kept over a few frames after it stops zooming.
const RECORDS: usize = 256;
/// While zooming, how much of a frame's area is drawn again in one frame, for cells
/// scaled too far: this much of it by curves takes a Pi 4 about 14 ms.
const REDRAWN: u64 = 12;
/// The same once the view has stopped, when every frame draws that much, and how
/// many outlines: 96 small stroked ones take a Pi 4 about 15 ms.
const SHARPENED: u64 = 24;
const SHARPENED_RECORDS: usize = 96;
/// How far a cell is scaled, up or down, before it's drawn again.
const FAR: f32 = 2.0;
/// How finely a place within a pixel is told apart.
const PHASES: f32 = 256.0;
/// Frames an outline is remembered for, to see whether it's drawn again.
const SEEN_FOR: u64 = 4;
/// Frames with nothing drawn from it before the atlas is let go.
const IDLE: u64 = 600;
/// The atlas before goes after this many frames without use.
const OLD_FOR: u64 = 30;
/// Rows are in steps of this many texels, so cells of nearly a height share one.
const ROW_STEP: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    outline: CurveKey,
    /// Pixels an outline unit, and the blur, as bits.
    size: [u32; 2],
    /// The layer's transform without its translation, as bits.
    linear: [u32; 4],
    phase: [i32; 2],
    even_odd: bool,
    /// A gradient and the colour over it, hashed; 0 for a plain colour.
    paint: u64,
}

/// A layer's transform, but for whole pixels it's moved by.
type Through = ([u32; 4], [i32; 2]);

/// `v` as a whole pixel and a place within it.
fn within(v: f32) -> (i32, i32) {
    let base = v.floor();
    let phase = ((v - base) * PHASES).round() as i32;
    if phase == PHASES as i32 { (base as i32 + 1, 0) } else { (base as i32, phase) }
}

/// Where an outline's pixels are.
#[derive(Debug, Clone, Copy)]
struct Cell {
    at: [u32; 2],
    size: [u32; 2],
    /// From the whole pixel its origin is in to its corner.
    off: [i32; 2],
    /// The same from its origin itself.
    from: [f32; 2],
    used: u64,
}

/// An outline drawn from its cell.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct Still {
    rect: [f32; 4],
    at: [f32; 4],
    color: [f32; 4],
}

/// An outline drawn from its cell at another size.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct Scaled {
    rect: [f32; 4],
    part: [f32; 4],
    cell: [f32; 4],
    color: [f32; 4],
    own: [f32; 4],
}

/// How to draw one outline.
pub(crate) enum How {
    /// By the curve shader.
    Curves,
    /// From its cell.
    Still(Still),
    /// From its cell, once `Record` has drawn it there.
    Record(Still, Record),
    /// From a cell kept at another zoom.
    Scaled(Scaled, From),
    /// Its clip hides all of it.
    Hidden,
}

/// A cell to draw this frame.
pub(crate) struct Record {
    /// What draws it: its outline, unclipped.
    pub instance: CurveInstance,
    /// The cell: x, y, w, h.
    pub cell: [u32; 4],
    /// Where the frame's corner goes in the atlas, for the outline to land on it.
    pub frame_at: [f32; 2],
    /// Some of it is off the frame, where a viewport moved by `frame_at` would cut
    /// it off: it's drawn through a transform moved by that instead.
    pub off_frame: bool,
}

/// Rows of cells, each filled from the left.
#[derive(Default)]
struct Rows {
    side: u32,
    /// Each one's top, height and how much of it is taken.
    rows: Vec<[u32; 3]>,
    next: u32,
    /// Texels taken since it was last emptied.
    taken: u64,
}

impl Rows {
    fn new(side: u32) -> Rows {
        Rows { side, ..Rows::default() }
    }

    fn place(&mut self, w: u32, h: u32) -> Option<[u32; 2]> {
        let tall = h.next_multiple_of(ROW_STEP);
        let side = self.side;
        // The lowest row it fits in, unless it would waste over a third of it.
        let fits = |r: &&mut [u32; 3]| r[1] >= h && r[1] <= tall + tall / 2 && r[2] + w <= side;
        let at = if let Some(r) = self.rows.iter_mut().filter(fits).min_by_key(|r| r[1]) {
            let at = [r[2], r[0]];
            r[2] += w;
            at
        } else {
            if w > side || self.next + h > side {
                return None;
            }
            let tall = tall.min(side - self.next);
            self.rows.push([self.next, tall, w]);
            self.next += tall;
            [0, self.next - tall]
        };
        self.taken += u64::from(w) * u64::from(h);
        Some(at)
    }
}

struct Atlas {
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// Nothing is in it yet: clear it before drawing in it.
    fresh: bool,
}

/// An atlas that filled up while zooming, with what was kept at zooms passed since:
/// drawn from, scaled, until each cell is drawn again in the new one.
struct Old {
    atlas: Atlas,
    cells: HashMap<Key, Cell>,
    latest: HashMap<Key, (Key, f32)>,
    side: u32,
    /// The last frame it was drawn from.
    last: u64,
}

/// What a run of copies is drawn from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum From {
    /// As they were kept.
    Exact,
    /// Scaled.
    Scaled,
    /// Scaled, from the atlas before.
    Old,
}

pub(crate) struct Stills {
    on: bool,
    pipeline: wgpu::RenderPipeline,
    scaled: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    atlas: Option<Atlas>,
    old: Option<Old>,
    /// Which of [`SIDES`] it is.
    step: usize,
    rows: Rows,
    cells: HashMap<Key, Cell>,
    /// Each upright outline's cell drawn last, whatever its zoom (its key has none),
    /// and the zoom it was drawn at.
    latest: HashMap<Key, (Key, f32)>,
    /// A canvas is zooming in this frame, and texels drawn again for it.
    zooming: bool,
    /// ...that has stopped, and whether it had in the frame before.
    stopped: bool,
    had_stopped: bool,
    redrawn: u64,
    /// How many of this frame's were drawn scaled that needn't stay so.
    soft: usize,
    seen: HashMap<Key, u64>,
    /// The transforms layers were drawn through lately, and when: this frame's, and
    /// the last before it.
    through: HashMap<Through, [u64; 2]>,
    /// The last one asked about, and whether it's settled.
    settled: Option<(Through, bool)>,
    frame: u64,
    /// The last frame a cell was used in, and texels used in this one and the last.
    last: u64,
    using: u64,
    used: u64,
    /// The atlas filled up: make room at the next frame's start.
    full: bool,
    recorded: usize,
    instances: wgpu::Buffer,
    capacity: usize,
    scaled_instances: wgpu::Buffer,
    scaled_capacity: usize,
}

impl Stills {
    pub(crate) fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Stills {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("still curves"),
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
        let shader = gpu_work::shader(device, wgpu::include_wgsl!("stills.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("still curves"),
            bind_group_layouts: &[Some(globals), Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |[vs, fs]: [&str; 2], stride, attributes: &[wgpu::VertexAttribute]| {
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("still curves"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some(vs),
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
                        entry_point: Some(fs),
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
            )
        };
        let exact = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let scaled = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("still curves"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let capacity = 64;
        Stills {
            on: true,
            pipeline: pipeline(["vs_main", "fs_main"], std::mem::size_of::<Still>() as u64, &exact),
            scaled: pipeline(["vs_scaled", "fs_scaled"], std::mem::size_of::<Scaled>() as u64, &scaled),
            sampler,
            layout,
            format,
            atlas: None,
            step: 0,
            rows: Rows::new(SIDES[0]),
            cells: HashMap::default(),
            latest: HashMap::default(),
            old: None,
            zooming: false,
            stopped: false,
            had_stopped: false,
            redrawn: 0,
            soft: 0,
            seen: HashMap::default(),
            through: HashMap::default(),
            settled: None,
            frame: 0,
            last: 0,
            using: 0,
            used: 0,
            full: false,
            recorded: 0,
            instances: Self::buffer(device, "still curve instances", capacity, std::mem::size_of::<Still>()),
            capacity,
            scaled_instances: Self::buffer(
                device,
                "scaled curve instances",
                capacity,
                std::mem::size_of::<Scaled>(),
            ),
            scaled_capacity: capacity,
        }
    }

    fn buffer(device: &wgpu::Device, label: &str, capacity: usize, each: usize) -> wgpu::Buffer {
        gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some(label),
                size: (capacity * each) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )
    }

    /// Keep still curves, or draw them all every frame.
    pub(crate) fn set_on(&mut self, on: bool) {
        self.on = on;
        self.old = None;
        self.forget();
        self.atlas = None;
        self.step = 0;
        self.rows = Rows::new(SIDES[0]);
    }

    /// Let go of every cell, keeping the texture.
    pub(crate) fn forget(&mut self) {
        self.cells.clear();
        self.latest.clear();
        self.seen.clear();
        self.rows = Rows::new(self.rows.side);
        (self.using, self.used, self.full) = (0, 0, false);
        if let Some(a) = &mut self.atlas {
            a.fresh = true;
        }
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
        self.settled = None;
        self.recorded = 0;
        self.using = 0;
        self.redrawn = 0;
        self.soft = 0;
        let zooming = std::mem::take(&mut self.zooming);
        let stopped = std::mem::take(&mut self.stopped);
        let had_stopped = std::mem::replace(&mut self.had_stopped, stopped);
        let stops = stopped && !had_stopped;
        // All of it is about to be drawn again: in a new one, if this would fill up on
        // the way.
        let side = u64::from(self.rows.side);
        if stops && zooming && self.rows.taken * 4 > side * side && !self.old_in_use() {
            self.full = true;
        }
        if !self.full {
            return;
        }
        // While zooming, what there is stands in for what there's no room for: it's
        // drawn from until all of it is in a new one.
        if zooming {
            if !self.old_in_use()
                && let Some(atlas) = self.atlas.take()
            {
                self.old = Some(Old {
                    atlas,
                    cells: std::mem::take(&mut self.cells),
                    latest: std::mem::take(&mut self.latest),
                    side: self.rows.side,
                    last: self.frame,
                });
                self.step = (self.step + 1).min(SIDES.len() - 1);
                self.rows = Rows::new(SIDES[self.step]);
                self.forget();
            }
            return;
        }
        // Emptied only if most of it is no longer drawn: a frame that needs more
        // than it holds keeps what it has, and draws the rest by curves.
        if self.used * 2 < self.rows.taken {
            self.forget();
        } else if self.step + 1 < SIDES.len() {
            self.step += 1;
            self.atlas = None;
            self.rows = Rows::new(SIDES[self.step]);
            self.forget();
        }
        self.full = false;
    }

    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.used = self.using;
        self.seen.retain(|_, at| frame - *at < SEEN_FOR);
        self.through.retain(|_, at| frame - at[0] < SEEN_FOR);
        self.old.take_if(|o| frame - o.last > OLD_FOR);
        if self.atlas.is_some() && frame - self.last > IDLE {
            self.set_on(self.on);
        }
    }

    /// The atlas's side, in texels.
    pub(crate) fn side(&self) -> u32 {
        self.rows.side
    }

    /// Bytes the atlas takes, and the cells in it.
    pub(crate) fn kept(&self) -> (u64, usize) {
        let bytes = |side: u32| u64::from(side) * u64::from(side) * 4;
        let old = self.old.as_ref().map_or(0, |o| bytes(o.side));
        (old + self.atlas.as_ref().map_or(0, |_| bytes(self.rows.side)), self.cells.len())
    }

    /// The atlas before this one is still drawn from.
    fn old_in_use(&self) -> bool {
        self.old.as_ref().is_some_and(|o| self.frame - o.last < 2)
    }

    /// How many of this frame's were drawn scaled, that another frame of the same
    /// could draw sharp.
    pub(crate) fn soft(&self) -> usize {
        self.soft
    }

    /// Whether a layer was drawn through `t` in an earlier frame too.
    fn settled(&mut self, t: Through) -> bool {
        if let Some((last, settled)) = self.settled
            && last == t
        {
            return settled;
        }
        let at = self.through.entry(t).or_insert([self.frame, 0]);
        if at[0] != self.frame {
            *at = [self.frame, at[0]];
        }
        let settled = at[1] != 0;
        self.settled = Some((t, settled));
        settled
    }

    /// How to draw outline `outline`, which `i` would draw on a frame of `size`
    /// through `xf` (physical). `paint` is its gradient's hash, 0 for none, and
    /// `zooming` its layer's.
    pub(crate) fn how(
        &mut self,
        outline: CurveKey,
        i: &CurveInstance,
        xf: Option<&Affine>,
        size: (u32, u32),
        paint: u64,
        zooming: u32,
    ) -> How {
        if !self.on {
            return How::Curves;
        }
        let xf = xf.copied().unwrap_or(Affine::IDENTITY);
        let linear = [xf.a, xf.b, xf.c, xf.d].map(f32::to_bits);
        // Not even a cell that matches by chance: switching between the two ways
        // for a few letters costs more than it saves.
        let upright = xf.b == 0.0 && xf.c == 0.0 && xf.a > 0.0 && xf.d > 0.0;
        let stopped = zooming > 1;
        let zooming = zooming > 0 && upright;
        self.zooming |= zooming;
        self.stopped |= zooming && stopped;
        let settled = self.settled((linear, [within(xf.e).1, within(xf.f).1]));
        if !zooming && !settled {
            return How::Curves;
        }
        let (x, y) = xf.apply(i.origin[0], i.origin[1]);
        let ((bx, px), (by, py)) = (within(x), within(y));
        let paint = if paint == 0 { 0 } else { hash(&(paint, i.color.map(f32::to_bits))) };
        let key = Key {
            outline,
            size: [i.origin[2].to_bits(), i.origin[3].to_bits()],
            linear,
            phase: [px, py],
            even_odd: i.glyph[2] & 2 != 0,
            paint,
        };
        // Its box before the transform, a blur's reach included.
        let [w, s, e, n] = i.bbox;
        let (em, blur) = (i.origin[2], i.origin[3]);
        let world = [
            i.origin[0] + (w - blur) * em,
            i.origin[1] - (n + blur) * em,
            i.origin[0] + (e + blur) * em,
            i.origin[1] - (s - blur) * em,
        ];
        let [cx, cy, cw, ch] = i.clip;
        // A copy can only be cut upright.
        if !upright && (world[0] < cx || world[1] < cy || world[2] > cx + cw || world[3] > cy + ch) {
            return How::Curves;
        }

        let any_zoom = Key { linear: [0; 4], phase: [0; 2], ..key };
        // Zooming: from the cell there is, unless it's too far from this size (or the
        // view has stopped) and there's time to draw it again.
        let mut was = None;
        if zooming && !self.cells.contains_key(&key) {
            if let Some((key, zoom)) = self.latest.get(&any_zoom)
                && let Some(c) = self.cells.get_mut(key)
            {
                if c.used != self.frame {
                    c.used = self.frame;
                    self.using += u64::from(c.size[0]) * u64::from(c.size[1]);
                }
                was = Some((*c, *zoom, From::Scaled));
            } else if let Some(o) = &mut self.old
                && let Some((key, zoom)) = o.latest.get(&any_zoom)
                && let Some(c) = o.cells.get(key)
            {
                o.last = self.frame;
                was = Some((*c, *zoom, From::Old));
            }
        }
        let mut stale = None;
        if let Some((c, zoom, from)) = was {
            let k = xf.a / zoom;
            self.last = self.frame;
            let [w, h] = c.size.map(|v| v as f32);
            let (left, top) = (x + c.from[0] * k, y + c.from[1] * k);
            let ((x0, y0), (x1, y1)) = (xf.apply(cx, cy), xf.apply(cx + cw, cy + ch));
            let (l, t) = (left.max(x0).max(0.0), top.max(y0).max(0.0));
            let r = (left + w * k).min(x1).min(size.0 as f32);
            let b = (top + h * k).min(y1).min(size.1 as f32);
            if l >= r || t >= b {
                return How::Hidden;
            }
            let [ax, ay] = c.at.map(|v| v as f32);
            let a = i.color[3];
            let scaled = Scaled {
                rect: [l, t, r - l, b - t],
                part: [ax + (l - left) / k, ay + (t - top) / k, (r - l) / k, (b - t) / k],
                cell: [ax, ay, ax + w, ay + h],
                color: [i.color[0] * a, i.color[1] * a, i.color[2] * a, a],
                own: [if paint == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            };
            let scaled = How::Scaled(scaled, from);
            let share = if stopped { SHARPENED } else { REDRAWN };
            let time = self.redrawn < u64::from(size.0) * u64::from(size.1) / share;
            if self.full {
                // Sharp in the next atlas, unless this one is the next already.
                self.soft += usize::from(!stopped || !self.old_in_use());
                return scaled;
            }
            if !time || (!stopped && (1.0 / FAR..=FAR).contains(&k)) {
                self.soft += 1;
                return scaled;
            }
            stale = Some(scaled);
        }

        let mut record = None;
        let cell = if let Some(c) = self.cells.get_mut(&key) {
            c
        } else {
            let records = if stopped { SHARPENED_RECORDS } else { RECORDS };
            // Zooming, one never kept is drawn by curves whether it's kept or not.
            let again = zooming || self.seen.insert(key, self.frame).is_some_and(|at| at != self.frame);
            if !again || (self.recorded >= records && (!zooming || stale.is_some())) {
                self.soft += usize::from(stale.is_some());
                return stale.unwrap_or(How::Curves);
            }
            // Every pixel it touches, and one round them.
            let r = crate::scene::Rect {
                x: world[0],
                y: world[1],
                w: world[2] - world[0],
                h: world[3] - world[1],
            };
            let b = xf.bounds(r);
            let (l, t) = ((b.x - 1.0).floor(), (b.y - 1.0).floor());
            let (wide, tall) = ((b.x + b.w + 1.0).ceil() - l, (b.y + b.h + 1.0).ceil() - t);
            // Bigger than the frame, most of it may be off it: only that part's drawn
            // by curves.
            if !(wide >= 1.0 && tall >= 1.0 && wide <= size.0 as f32 && tall <= size.1 as f32) {
                return stale.unwrap_or(How::Curves);
            }
            let Some(at) = self.rows.place(wide as u32, tall as u32) else {
                self.full = true;
                self.soft += usize::from(stale.is_some());
                return stale.unwrap_or(How::Curves);
            };
            self.recorded += 1;
            if stale.is_some() {
                self.redrawn += wide as u64 * tall as u64;
            }
            if upright {
                self.latest.insert(any_zoom, (key, xf.a));
            }
            let cell = [at[0], at[1], wide as u32, tall as u32];
            const ALL: [f32; 4] = [-1e9, -1e9, 2e9, 2e9];
            let color = if paint == 0 { [1.0; 4] } else { i.color };
            record = Some(Record {
                instance: CurveInstance { clip: ALL, color, ..*i },
                cell,
                frame_at: [at[0] as f32 - l, at[1] as f32 - t],
                off_frame: l < 0.0 || t < 0.0 || l + wide > size.0 as f32 || t + tall > size.1 as f32,
            });
            let off = [l as i32 - bx, t as i32 - by];
            let from = [l - x, t - y];
            self.cells.entry(key).or_insert(Cell { at, size: [cell[2], cell[3]], off, from, used: 0 })
        };
        if cell.used != self.frame {
            cell.used = self.frame;
            self.using += u64::from(cell.size[0]) * u64::from(cell.size[1]);
        }
        self.last = self.frame;

        // The pixels of it whose centres are in the clip and on the frame.
        let (left, top) = (bx + cell.off[0], by + cell.off[1]);
        let (mut l, mut t) = (left.max(0), top.max(0));
        let mut r = (left + cell.size[0] as i32).min(size.0 as i32);
        let mut b = (top + cell.size[1] as i32).min(size.1 as i32);
        if upright {
            let (x0, y0) = xf.apply(cx, cy);
            let (x1, y1) = xf.apply(cx + cw, cy + ch);
            l = l.max((x0 - 0.5).ceil() as i32);
            t = t.max((y0 - 0.5).ceil() as i32);
            r = r.min((x1 - 0.5).ceil() as i32);
            b = b.min((y1 - 0.5).ceil() as i32);
        }
        let shows = l < r && t < b;
        let a = i.color[3];
        let still = Still {
            rect: if shows { [l as f32, t as f32, (r - l) as f32, (b - t) as f32] } else { [0.0; 4] },
            at: [
                (cell.at[0] as i32 + l - left) as f32,
                (cell.at[1] as i32 + t - top) as f32,
                if paint == 0 { 0.0 } else { 1.0 },
                0.0,
            ],
            color: [i.color[0] * a, i.color[1] * a, i.color[2] * a, a],
        };
        match record {
            Some(r) => How::Record(still, r),
            None if shows => How::Still(still),
            None => How::Hidden,
        }
    }

    /// The atlas, made if it isn't there, and whether to clear it first.
    pub(crate) fn atlas(&mut self, device: &wgpu::Device) -> (&wgpu::TextureView, bool) {
        let side = self.rows.side;
        let atlas = self.atlas.get_or_insert_with(|| {
            let texture = gpu_work::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: Some("still curves"),
                    size: wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            );
            let view = texture.create_view(&Default::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("still curves"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            Atlas { view, bind_group, fresh: true }
        });
        let fresh = std::mem::take(&mut atlas.fresh);
        (&atlas.view, fresh)
    }

    pub(crate) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        stills: &[Still],
        scaled: &[Scaled],
    ) {
        if stills.len() > self.capacity {
            self.capacity = stills.len().next_power_of_two();
            let each = std::mem::size_of::<Still>();
            self.instances = Self::buffer(device, "still curve instances", self.capacity, each);
        }
        if !stills.is_empty() {
            gpu_work::write_buffer(queue, &self.instances, 0, bytemuck::cast_slice(stills));
        }
        if scaled.len() > self.scaled_capacity {
            self.scaled_capacity = scaled.len().next_power_of_two();
            let each = std::mem::size_of::<Scaled>();
            self.scaled_instances =
                Self::buffer(device, "scaled curve instances", self.scaled_capacity, each);
        }
        if !scaled.is_empty() {
            gpu_work::write_buffer(queue, &self.scaled_instances, 0, bytemuck::cast_slice(scaled));
        }
    }

    /// Draw `range` of the stills last written, or the `scaled` ones. `globals` are
    /// the frame's, never a transform's.
    pub(crate) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        globals: &wgpu::BindGroup,
        range: std::ops::Range<u32>,
        from: From,
    ) {
        let atlas = match from {
            From::Old => self.old.as_ref().map(|o| &o.atlas),
            _ => self.atlas.as_ref(),
        };
        let Some(atlas) = atlas else { return };
        let (pipeline, instances) = match from {
            From::Exact => (&self.pipeline, &self.instances),
            From::Scaled | From::Old => (&self.scaled, &self.scaled_instances),
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &atlas.bind_group, &[]);
        pass.set_vertex_buffer(0, instances.slice(..));
        pass.draw(0..4, range);
    }
}

pub(crate) fn hash(v: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish().max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_hold_cells_without_overlap_until_they_are_full() {
        let mut rows = Rows::new(64);
        let mut taken: Vec<[u32; 4]> = Vec::new();
        for n in 0..200u32 {
            let (w, h) = (5 + n * 7 % 13, 3 + n * 5 % 17);
            let Some([x, y]) = rows.place(w, h) else { continue };
            assert!(x + w <= 64 && y + h <= 64, "{w}x{h} at {x},{y}");
            for t in &taken {
                assert!(x >= t[0] + t[2] || t[0] >= x + w || y >= t[1] + t[3] || t[1] >= y + h);
            }
            taken.push([x, y, w, h]);
        }
        assert!(taken.len() > 20, "{}", taken.len());
        assert_eq!(rows.place(65, 1), None);
    }
}

#[cfg(test)]
mod gpu_tests {
    use std::sync::Arc;

    use super::{OLD_FOR, SHARPENED_RECORDS};
    use crate::headless::{Image, Offscreen};
    use crate::render::FrameStats;
    use crate::scene::{Align, DrawList, Layer, Paint, PathItem, Rect, Rgba, TextItem};
    use crate::transform::Affine;

    const W: u32 = 360;
    const H: u32 = 240;

    fn letters(at: (f32, f32), clip: Rect) -> TextItem {
        TextItem {
            node: 1,
            slot: 0,
            text: "Sage".into(),
            font: crate::style::Font { size: 90.0, ..Default::default() },
            color: Rgba([20, 60, 160, 200]),
            align: Align::Left,
            icon: None,
            truncate: false,
            highlight: None,
            runs: None,
            stroke: None,
            effects: None,
            fill: None,
            rect: Rect { x: at.0, y: at.1, w: 300.0, h: 120.0 },
            clip,
        }
    }

    fn shape(at: (f32, f32), scale: f32, gradient: Option<&str>, stroked: bool, clip: Rect) -> PathItem {
        let geometry =
            crate::paths::inline("M10 90 Q10 10 90 10 Q90 90 10 90 Z M30 70 Q50 50 70 30").expect("a path");
        let style = crate::style::Scope::system(Arc::new(crate::style::Sheet::default()), false).root(None);
        let paint = if stroked {
            Paint::Stroke(Arc::new(crate::paths::Stroke { width: 7.0, ..Default::default() }))
        } else {
            Paint::Fill { even_odd: false }
        };
        PathItem {
            node: 2,
            geometry,
            origin: at,
            scale,
            color: if gradient.is_some() { Rgba([0, 0, 0, 0]) } else { Rgba([200, 40, 60, 255]) },
            gradient: gradient.map(|g| Arc::new(style.resolve_gradient(g).expect("a gradient"))),
            paint,
            rect: Rect { x: at.0, y: at.1, w: 100.0 * scale, h: 100.0 * scale },
            clip,
        }
    }

    /// Letters, shapes plain, stroked, cut by a clip and with a gradient, moved by
    /// `by`, on two layers: one as it is and one through `xf`.
    fn scene(by: (f32, f32), xf: Affine) -> DrawList {
        let all = Rect::INFINITE;
        let cut = Rect { x: 200.3 + by.0, y: 20.2 + by.1, w: 60.3, h: 55.7 };
        let paths = vec![
            shape((20.3 + by.0, 10.6 + by.1), 1.0, None, false, all),
            shape((60.0 + by.0, 30.0 + by.1), 1.2, Some("linear-gradient(40deg, #f80, #08f8)"), false, all),
            shape((190.0 + by.0, 10.0 + by.1), 0.9, None, true, cut),
            shape((-30.0 + by.0, 150.0 + by.1), 1.1, None, true, all),
        ];
        let under = Layer { paths: paths.clone(), ..Layer::default() };
        let over = Layer {
            paths,
            texts: vec![letters((60.2 + by.0, 100.7 + by.1), all)],
            transform: Some(xf),
            ..Layer::default()
        };
        DrawList { layers: vec![under, over], ..DrawList::default() }
    }

    fn draw(gpu: &mut Offscreen, list: &DrawList) -> (Image, FrameStats) {
        let mut pixels = Vec::new();
        let white = Rgba([250, 250, 250, 255]);
        let stats = gpu.render(list, 1.0, white, None, |row| pixels.extend_from_slice(row)).expect("draws");
        (Image { width: W, height: H, pixels }, stats)
    }

    fn device() -> Option<Offscreen> {
        Offscreen::new(W, H, wgpu::TextureFormat::Rgba8UnormSrgb)
            .inspect_err(|e| eprintln!("no GPU adapter ({e}): skipped"))
            .ok()
    }

    /// The most any channel of any pixel differs by.
    fn apart(a: &Image, b: &Image) -> u8 {
        let mut most = 0;
        for y in 0..H {
            for x in 0..W {
                for (p, q) in a.pixel(x, y).iter().zip(b.pixel(x, y)) {
                    most = most.max(p.abs_diff(q));
                }
            }
        }
        most
    }

    #[test]
    fn still_curves_are_copied_and_look_the_same() {
        let (Some(mut kept), Some(mut fresh)) = (device(), device()) else { return };
        fresh.set_still_curves(false);
        let xfs = [
            Affine::translate(3.25, -2.6),
            Affine::scale(1.31, 1.31).then(&Affine::translate(-40.0, -20.7)),
            Affine::translate(-100.0, -100.0)
                .then(&Affine::rotate(20.0))
                .then(&Affine::translate(130.0, 90.0)),
        ];
        for xf in xfs {
            let list = scene((0.0, 0.0), xf);
            let (truth, all) = draw(&mut fresh, &list);
            let (first, stats) = draw(&mut kept, &list);
            assert!(apart(&first, &truth) <= 3, "{xf:?}: the first frame is drawn by curves");
            assert_eq!(all.stills, 0);
            assert!(stats.curves > 0, "{stats:?}");
            for frame in 2..6 {
                let (img, stats) = draw(&mut kept, &list);
                let by = apart(&img, &truth);
                assert!(by <= 3, "{xf:?}: frame {frame} is {by} levels off");
                assert!(frame == 2 || stats.stills > 0, "{xf:?}: frame {frame}: {stats:?}");
                // Turned, the one its clip cuts can't be copied.
                let left = if xf.b == 0.0 { 0 } else { 1 };
                assert!(frame < 5 || stats.curves == left, "{xf:?}: frame {frame}: {stats:?}");
            }
        }
    }

    #[test]
    fn moving_by_whole_pixels_and_recolouring_draw_no_curves() {
        let (Some(mut kept), Some(mut fresh)) = (device(), device()) else { return };
        fresh.set_still_curves(false);
        let xf = Affine::scale(1.25, 1.25);
        for _ in 0..4 {
            draw(&mut kept, &scene((0.0, 0.0), xf));
        }
        // Four units are five pixels through the transform.
        for n in 1..5 {
            let mut list = scene((4.0 * n as f32, 4.0), xf);
            for l in &mut list.layers {
                l.paths[0].color = Rgba([10, 120, 50, 90 + n as u8 * 30]);
            }
            let (img, stats) = draw(&mut kept, &list);
            assert_eq!(stats.curves, 0, "{stats:?}");
            let by = apart(&img, &draw(&mut fresh, &list).0);
            assert!(by <= 3, "{by} levels off after {n} moves");
        }
    }

    #[test]
    fn zooming_keeps_nothing() {
        let Some(mut kept) = device() else { return };
        for n in 0..30 {
            let k = 1.0 + n as f32 * 0.03;
            let mut list = scene((0.0, 0.0), Affine::scale(k, k));
            list.layers.remove(0);
            let (_, stats) = draw(&mut kept, &list);
            assert_eq!(stats.stills, 0);
        }
        assert_eq!(kept.still_curves(), (0, 0));
    }

    #[test]
    fn panning_by_parts_of_a_pixel_keeps_nothing() {
        let Some(mut kept) = device() else { return };
        for n in 0..30 {
            let mut list = scene((0.0, 0.0), Affine::translate(n as f32 * 1.37, 2.0));
            list.layers.remove(0);
            // Letters all over, so some land where others were.
            let more = (0..40).map(|k| {
                let mut t = letters((k as f32 * 7.3, k as f32 * 5.0), Rect::INFINITE);
                t.node = 100 + k;
                t
            });
            list.layers[0].texts.extend(more);
            assert_eq!(draw(&mut kept, &list).1.stills, 0, "frame {n}");
        }
    }

    /// The mean difference of a channel, over the picture.
    fn mean_apart(a: &Image, b: &Image) -> f64 {
        let sum: u64 = a.pixels.iter().zip(&b.pixels).map(|(p, q)| u64::from(p.abs_diff(*q))).sum();
        sum as f64 / a.pixels.len() as f64
    }

    #[test]
    fn a_canvas_being_zoomed_is_drawn_from_what_was_kept_and_sharp_once_it_settles() {
        let (Some(mut kept), Some(mut fresh)) = (device(), device()) else { return };
        fresh.set_still_curves(false);
        let at = |k: f32, zooming: u32| {
            let mut list = scene((0.0, 0.0), Affine::scale(k, k).then(&Affine::translate(3.3, -7.8)));
            list.layers.remove(0);
            list.layers[0].zooming = zooming;
            list
        };
        for _ in 0..4 {
            draw(&mut kept, &at(1.0, 0));
        }
        let shapes = draw(&mut fresh, &at(1.0, 0)).1.curves;
        let mut redrawn = 0;
        // In to three times the size, then out to a third.
        for n in (0..=22).chain((-22..22).rev()) {
            let k = 1.05f32.powi(n);
            let (img, stats) = draw(&mut kept, &at(k, 1));
            let (truth, _) = draw(&mut fresh, &at(k, 0));
            assert!(stats.curves < shapes, "zoom {k}: {stats:?}");
            let off = mean_apart(&img, &truth);
            assert!(off < 1.5, "zoom {k}: {off} levels off on average");
            redrawn += stats.curves;
        }
        assert!(redrawn > 0 && redrawn < shapes * 8, "{redrawn} drawn again of {shapes}");
        // Stopped there, it's drawn sharp before it's said to have settled.
        let last = 1.2;
        assert!(draw(&mut kept, &at(last, 1)).1.soft > 0);
        let mut frames = 0;
        while draw(&mut kept, &at(last, 2)).1.soft > 0 {
            frames += 1;
            assert!(frames < 10);
        }
        assert!(frames > 0);
        let (img, stats) = draw(&mut kept, &at(last, 0));
        assert_eq!((stats.curves, stats.stills), (0, shapes));
        assert!(apart(&img, &draw(&mut fresh, &at(last, 0)).0) <= 3, "sharp again");
    }

    #[test]
    fn a_first_zoom_keeps_what_it_draws() {
        let Some(mut kept) = device() else { return };
        let mut counts = Vec::new();
        for n in 0..6 {
            let k = 1.0 + n as f32 * 0.02;
            let mut list = scene((0.0, 0.0), Affine::scale(k, k));
            list.layers.remove(0);
            list.layers[0].zooming = 1;
            counts.push(draw(&mut kept, &list).1.curves);
        }
        assert!(counts[0] > 0 && counts[1..].iter().all(|c| *c == 0), "{counts:?}");
    }

    #[test]
    fn an_atlas_filled_while_zooming_is_drawn_from_till_the_next_has_it_all() {
        let (Some(mut kept), Some(mut fresh)) = (device(), device()) else { return };
        fresh.set_still_curves(false);
        // Drawn again at every other zoom, these fill an atlas many times over.
        let at = |k: f32, zooming: u32| {
            let paths = (0..60)
                .map(|n| {
                    let at = ((n % 10) as f32 * 11.0 + n as f32 / 64.0, (n / 10) as f32 * 11.0);
                    shape(at, 0.4, None, n % 2 == 0, Rect::INFINITE)
                })
                .collect();
            let layer = Layer { paths, transform: Some(Affine::scale(k, k)), zooming, ..Layer::default() };
            DrawList { layers: vec![layer], ..DrawList::default() }
        };
        for _ in 0..4 {
            draw(&mut kept, &at(1.0, 0));
        }
        let mut most = 0;
        for n in 0..60 {
            let k = if n % 2 == 0 { 0.9 + n as f32 / 1000.0 } else { 2.2 - n as f32 / 1000.0 };
            let (img, _) = draw(&mut kept, &at(k, 1));
            // Each stops for a while, so is drawn sharp.
            for step in 2..8 {
                draw(&mut kept, &at(k, step));
            }
            assert!(mean_apart(&img, &draw(&mut fresh, &at(k, 0)).0) < 4.0, "zoom {k}");
            most = most.max(kept.still_curves().0);
        }
        assert!(most > 2048 * 2048 * 4, "an atlas filled: {most}");
        let mut frames = 0;
        while draw(&mut kept, &at(1.5, 2 + frames)).1.soft > 0 {
            frames += 1;
            assert!(frames < 40);
        }
        let (img, stats) = draw(&mut kept, &at(1.5, 0));
        assert_eq!(stats.curves, 0);
        assert!(apart(&img, &draw(&mut fresh, &at(1.5, 0)).0) <= 3);
        // And the one before goes.
        for _ in 0..40 {
            draw(&mut kept, &at(1.5, 0));
        }
        assert_eq!(kept.still_curves().0, 2048 * 2048 * 4);
    }

    #[test]
    fn every_zoom_that_stops_is_drawn_sharp_without_starting_over() {
        let Ok(mut kept) = Offscreen::new(1920, 1080, wgpu::TextureFormat::Rgba8UnormSrgb) else { return };
        // Enough that three zooms' worth don't fit an atlas.
        const SHAPES: usize = 1000;
        let mut curves = |k: f32, zooming: u32| {
            let paths = (0..SHAPES)
                .map(|n| {
                    // Each its own place within a pixel, at any zoom, so its own cell.
                    let part = (n as f32 * 0.618_034).fract();
                    let at = ((n % 40) as f32 * 46.0 + part, (n / 40) as f32 * 40.0 + (part * 37.0).fract());
                    shape(at, 0.55, None, n % 2 == 0, Rect::INFINITE)
                })
                .collect();
            let layer = Layer { paths, transform: Some(Affine::scale(k, k)), zooming, ..Layer::default() };
            let list = DrawList { layers: vec![layer], ..DrawList::default() };
            let stats = kept.render(&list, 1.0, Rgba([250, 250, 250, 255]), None, |_| ()).expect("draws");
            (stats.curves, stats.soft, kept.still_curves().1)
        };
        for _ in 0..20 {
            curves(0.98, 0);
        }
        for k in [0.8, 0.85, 0.9, 0.95, 1.0] {
            curves(k, 1);
            let (mut drawn, mut frames) = (0, 0);
            let cells = loop {
                let (sharp, soft, cells) = curves(k, 2 + frames);
                assert!(sharp <= SHARPENED_RECORDS);
                (drawn, frames) = (drawn + sharp, frames + 1);
                if soft == 0 {
                    break cells;
                }
                assert!(frames < 100, "zoom {k}");
            };
            // Only the first frame's share may be drawn twice.
            assert!(drawn >= SHAPES * 9 / 10 && cells >= SHAPES * 9 / 10, "zoom {k}: {drawn}, {cells}");
            assert!(drawn <= SHAPES + SHARPENED_RECORDS, "zoom {k}: {drawn}");
            for _ in 0..OLD_FOR + 2 {
                assert_eq!(curves(k, 0).0, 0);
            }
        }
    }

    #[test]
    fn a_full_atlas_grows_or_draws_the_rest_by_curves() {
        let (Some(mut kept), Some(mut fresh)) = (device(), device()) else { return };
        fresh.set_still_curves(false);
        // Each its own place within a pixel, so its own cell.
        let paths = (0..400)
            .map(|n| {
                let at =
                    ((n % 20) as f32 * 10.0 + n as f32 / 64.0, (n / 20) as f32 * 5.0 + (n / 64) as f32 / 8.0);
                shape(at, 1.3, None, n % 2 == 0, Rect::INFINITE)
            })
            .collect();
        let list = DrawList { layers: vec![Layer { paths, ..Layer::default() }], ..DrawList::default() };
        let truth = draw(&mut fresh, &list).0;
        let mut last = FrameStats::default();
        for _ in 0..8 {
            let (img, stats) = draw(&mut kept, &list);
            assert!(apart(&img, &truth) <= 3);
            last = stats;
        }
        let (bytes, cells) = kept.still_curves();
        assert_eq!(bytes, 2048 * 2048 * 4);
        assert!(cells > 200 && last.curves + last.stills == 400, "{cells}: {last:?}");
    }
}
