//! `kms-probe --bench`: where a frame's time goes, in one run.
//!
//! Each section times one question about drawing on the Pi 4 (V3D, a tiled GPU):
//!
//! - **floor:** what a render pass costs before anything is drawn in it: clearing
//!   or loading the whole screen's tiles, into the linear scanout buffer and into a
//!   GPU-owned (tiled) texture. The suspected fixed cost of every repaint.
//! - **rect:** the cost of repainting one rectangle, by method: today's (a
//!   full-screen pass with a scissor), a render target aliasing just that rectangle
//!   of the scanout buffer (so the pass's render area is only that), and drawing
//!   into a scratch texture then copying it in.
//! - **alias-check:** whether those aliases and copies land on exactly the right
//!   pixels, at aligned and unaligned positions: a fast method that draws in the
//!   wrong place is no use.
//! - **scene:** the compositor's own renderer drawing the demo desktop with one
//!   damage rectangle of each size, split into CPU encoding and GPU time.
//! - **complexity:** full frames with more and more windows, and an animated
//!   frame: what the CPU (draw list, encoding) and GPU spend per window.
//! - **pipeline:** frames drawn back to back with the CPU waiting for the GPU each
//!   time (as today) against the CPU encoding the next frame while the GPU draws.
//! - **memory:** CPU writes into scanout memory, CPU copies, and GPU uploads, in
//!   MB/s, to put the GPU numbers against what the bus can do.
//! - **layer:** a caret-sized change in a window's buffer, by method, and what an
//!   extra pass or an extra submit costs (`layer.rs`).
//! - **alloc:** what making a texture costs on the CPU, first use and re-use
//!   (`alloc.rs`).
//! - **effects:** each built-in shader effect on a window-sized node, and two
//!   other ways to blur (`effects.rs`).
//! - **upload:** getting a window's or a photo's pixels to the GPU: `write_texture`,
//!   from another thread, and a CPU-filled dma-buf imported (`upload.rs`).
//! - **planes:** a window on an HVS overlay plane, moved or faded by atomic commits
//!   with no GPU drawing (`planes.rs`). Last, as it changes what's on screen.
//!
//! The sections after memory are in files of their own, under `bench/`.
//!
//! On Linux with a display it times the real scanout buffers, with one of them on
//! screen throughout, so the display's own reads compete for memory as they do in
//! use. Elsewhere (or with `--no-display`) the sections that need dma-bufs are
//! skipped and the rest draw into GPU-owned textures: useful for checking the bench
//! itself, not for Pi numbers.

use std::time::{Duration, Instant};

use compositor::alias;
use compositor::damage::DamageTracker;
use compositor::headless::Offscreen;
use compositor::render::Alias;
use compositor::scene::{Rect, Rgba, Scene};
use serde_json::{Value, json};

use crate::{Options, animate};

mod alloc;
mod canvas_plane;
#[cfg(target_os = "linux")]
mod dumb;
mod effects;
mod layer;
mod planes;
mod upload;

/// The scanout format (`compositor::backend::kms::display::RENDER_FORMAT`, which only
/// exists in KMS builds).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// What the CPU fills a buffer with before the GPU draws part of it.
const SENTINEL: u32 = 0x0033_6699;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// What the alias check draws: (1, 0, 0) in `FORMAT`, as a little-endian XRGB pixel.
const RED: u32 = 0x00ff_0000;

#[cfg(target_os = "linux")]
type Kms = compositor::backend::kms::display::Display;
/// No display off Linux: an `Option<&mut Kms>` there is always `None`.
#[cfg(not(target_os = "linux"))]
enum Kms {}

/// The sections, in the order they run; `--only` picks some by these names.
pub const SECTIONS: [&str; 14] = [
    "floor",
    "rect",
    "alias-check",
    "scene",
    "complexity",
    "pipeline",
    "memory",
    "layer",
    "alloc",
    "effects",
    "blur-variants",
    "upload",
    "planes",
    "canvas-plane",
];

/// Percentiles of a set of timings, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub p50: f64,
    pub p90: f64,
    pub min: f64,
    pub mean: f64,
}

pub fn summarize(v: &[Duration]) -> Summary {
    let mut ms: Vec<f64> = v.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let at =
        |p: f64| ms.get(((ms.len().saturating_sub(1)) as f64 * p).round() as usize).copied().unwrap_or(0.0);
    Summary {
        p50: at(0.5),
        p90: at(0.9),
        min: ms.first().copied().unwrap_or(0.0),
        mean: if ms.is_empty() { 0.0 } else { ms.iter().sum::<f64>() / ms.len() as f64 },
    }
}

impl Summary {
    fn json(&self) -> Value {
        json!({ "p50_ms": round3(self.p50), "p90_ms": round3(self.p90), "min_ms": round3(self.min), "mean_ms": round3(self.mean) })
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// A rectangle in physical pixels: x, y, width, height.
pub type Px = [u32; 4];

/// The rectangles the rect and scene sections repaint: from a text cursor's size
/// to the whole screen, each placed away from the corner (at a 64-pixel-aligned
/// spot, as V3D's tiles are 64 pixels or less on a side) and inside the screen.
pub fn rect_sizes(w: u32, h: u32) -> Vec<Px> {
    let sizes = [(64, 64), (256, 256), (512, 512), (1024, 768), (w / 2, h), (w, h)];
    let mut out: Vec<Px> = Vec::new();
    for (sw, sh) in sizes {
        let (sw, sh) = (sw.clamp(1, w), sh.clamp(1, h));
        let x = 256.min(w - sw) / 64 * 64;
        let y = 128.min(h - sh) / 64 * 64;
        let r = [x, y, sw, sh];
        if !out.contains(&r) {
            out.push(r);
        }
    }
    // Clamping to a small screen can make a later size smaller than an earlier one.
    out.sort_by_key(|&[_, _, w, h]| u64::from(w) * u64::from(h));
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// The rectangles the alias check draws: at the corner, aligned to a tile, aligned
/// only to 16 or to nothing, and of odd sizes. Those that don't fit are left out.
pub fn check_rects(w: u32, h: u32) -> Vec<Px> {
    [[0, 0, 128, 64], [64, 64, 128, 64], [16, 8, 100, 50], [13, 7, 100, 50], [1, 1, 61, 33]]
        .into_iter()
        .filter(|&[x, y, rw, rh]| x + rw <= w && y + rh <= h)
        .collect()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// Where to look after drawing `r` in a `w` x `h` buffer, and what should be there:
/// its corners inside (drawn) and the pixel just past each edge (untouched).
pub fn probe_points([x, y, rw, rh]: Px, w: u32, h: u32) -> Vec<((u32, u32), bool, &'static str)> {
    let mut p = vec![((x, y), true, "top left"), ((x + rw - 1, y + rh - 1), true, "bottom right")];
    if x > 0 {
        p.push(((x - 1, y), false, "left of it"));
    }
    if y > 0 {
        p.push(((x, y - 1), false, "above it"));
    }
    if x + rw < w {
        p.push(((x + rw, y + rh - 1), false, "right of it"));
    }
    if y + rh < h {
        p.push(((x + rw - 1, y + rh), false, "below it"));
    }
    p
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// "ok", or which probes were wrong. XRGB's X byte is ignored.
pub fn judge(probes: &[((u32, u32), bool, &'static str)], got: &[u32]) -> String {
    let wrong: Vec<String> = probes
        .iter()
        .zip(got)
        .filter(|((_, inside, _), px)| (*px & 0x00ff_ffff) != if *inside { RED } else { SENTINEL })
        .map(|(((x, y), inside, name), px)| {
            format!(
                "{name} ({x},{y}) is {:06x}, not {}",
                px & 0x00ff_ffff,
                if *inside { "drawn" } else { "untouched" }
            )
        })
        .collect();
    if wrong.is_empty() { "ok".into() } else { wrong.join("; ") }
}

/// GB/s moving `bytes` in `ms` milliseconds.
pub fn gbps(bytes: f64, ms: f64) -> f64 {
    if ms <= 0.0 { 0.0 } else { bytes / (ms / 1000.0) / 1e9 }
}

/// A pipeline that fills its scissor rectangle with the pass's blend constant: one
/// full-screen triangle, no buffers, no bind groups. The cheapest draw there is.
struct Solid(wgpu::RenderPipeline);

impl Solid {
    fn new(device: &wgpu::Device) -> Solid {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bench solid"),
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
                    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
                }
                @fragment fn fs() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }"
                    .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("bench solid"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let constant = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        };
        Solid(device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("bench solid"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState { color: constant, alpha: constant }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        }))
    }

    /// One pass over `view`: clear it to `color` or keep (load) what it holds, then
    /// fill each of `draws` (scissor rectangles, within the view) with `color`.
    fn pass(
        &self,
        enc: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        load: bool,
        draws: &[Px],
        color: wgpu::Color,
    ) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("bench"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(color) },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if draws.is_empty() {
            return;
        }
        pass.set_pipeline(&self.0);
        pass.set_blend_constant(color);
        for &[x, y, w, h] in draws {
            pass.set_scissor_rect(x, y, w, h);
            pass.draw(0..3, 0..1);
        }
    }
}

const GREY: wgpu::Color = wgpu::Color { r: 0.2, g: 0.2, b: 0.2, a: 1.0 };
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const RED_COLOR: wgpu::Color = wgpu::Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Bench<'a> {
    target: Offscreen,
    kms: Option<&'a mut Kms>,
    solid: Solid,
    w: u32,
    h: u32,
    frames: usize,
    warmup: usize,
    /// Scanout buffers the bench draws into; the display shows another one.
    buffers: [usize; 2],
    out: Vec<String>,
    rows: Vec<Value>,
}

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    for s in &o.only {
        if !SECTIONS.contains(&s.as_str()) {
            return Err(format!("--only: no section {s}; the sections are {}", SECTIONS.join(", ")));
        }
    }
    #[cfg(target_os = "linux")]
    let mut display = if o.no_display { None } else { Some(Kms::open_mode(o.card.as_deref(), 3, o.mode)?) };
    #[cfg(not(target_os = "linux"))]
    let mut display: Option<Kms> = None;

    let (w, h) = match &display {
        #[cfg(target_os = "linux")]
        Some(d) => d.size(),
        #[cfg(not(target_os = "linux"))]
        Some(d) => match *d {},
        None => o.mode.unwrap_or((3440, 1440)),
    };
    let target = Offscreen::new(1, 1, FORMAT)?;
    let solid = Solid::new(target.device());
    let mut env = vec![
        format!("Bench at {w}x{h}, {} frames a case after {} to warm up", o.bench_frames(), WARMUP),
        format!(
            "wgpu adapter: {} ({:?}, driver {} {})",
            target.adapter.name, target.adapter.backend, target.adapter.driver, target.adapter.driver_info
        ),
    ];
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut buffers = [0, 0];
    #[cfg(target_os = "linux")]
    if let Some(d) = display.as_mut() {
        // Put one buffer on screen and leave it there, so scanout reads memory
        // throughout as it does in use; draw into the other two.
        let front = d.back_index();
        d.fill_buffer(front, 0x0040_4040)?;
        d.flip()?;
        d.wait_for_flip()?;
        let others: Vec<usize> = (0..d.buffer_count()).filter(|&i| i != front).collect();
        buffers = [others[0], others[1]];
        env.push(format!(
            "DRM driver {}; output {} at {}x{} @ {} Hz; buffer {front} on screen throughout, drawing into {} and {}",
            d.driver(),
            d.output_name(),
            d.mode_size().0,
            d.mode_size().1,
            d.refresh_hz(),
            buffers[0],
            buffers[1]
        ));
        if !target.dmabuf_import {
            env.push("This driver can't import dma-bufs: the scanout sections are skipped.".into());
        }
    }
    if display.is_none() {
        env.push(
            "No display: drawing into GPU-owned textures, and skipping what needs scanout buffers. \
             Not Pi numbers."
                .into(),
        );
    }
    let mut b = Bench {
        target,
        kms: display.as_mut(),
        solid,
        w,
        h,
        frames: o.bench_frames(),
        warmup: WARMUP,
        buffers,
        out: env.clone(),
        rows: Vec::new(),
    };
    b.out.push(String::new());
    let wanted = |s: &str| o.only.is_empty() || o.only.iter().any(|x| x == s);
    let started = Instant::now();
    for section in SECTIONS {
        if !wanted(section) {
            continue;
        }
        let t = Instant::now();
        let result = match section {
            "floor" => b.floor(),
            "rect" => b.rect(),
            "alias-check" => b.alias_check(),
            "scene" => b.scene(),
            "complexity" => b.complexity(),
            "pipeline" => b.pipeline(),
            "memory" => b.memory(),
            "layer" => b.layer(),
            "alloc" => b.alloc(),
            "effects" => b.effects(),
            "blur-variants" => b.blur(),
            "upload" => b.upload(),
            "planes" => b.planes(),
            _ => b.canvas_plane(),
        };
        if let Err(e) = result {
            b.out.push(format!("**{section} failed:** {e}"));
            b.out.push(String::new());
        }
        eprintln!("kms-probe: bench {section} took {:.1} s", t.elapsed().as_secs_f64());
    }
    b.out.push(format!("Bench took {:.1} s", started.elapsed().as_secs_f64()));
    if let Some(path) = &o.json {
        let doc = json!({ "env": env, "width": w, "height": h, "frames": b.frames, "rows": b.rows });
        std::fs::write(path, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())? + "\n")
            .map_err(|e| format!("write {path}: {e}"))?;
    }
    Ok(b.out)
}

/// A scene frame drawn through aliases: timed, or why not.
enum Aliased {
    Timed { encode: Summary, gpu: Summary, whole: Summary, import: Duration },
    Skipped(&'static str),
}

impl Aliased {
    fn json(&self) -> Value {
        match self {
            Aliased::Timed { encode, gpu, whole, import } => json!({
                "encode": encode.json(), "gpu": gpu.json(), "whole": whole.json(),
                "import_ms": round3(import.as_secs_f64() * 1000.0) }),
            Aliased::Skipped(why) => json!({ "skipped": why }),
        }
    }
}

/// Why a scanout-only case didn't run.
const NO_DISPLAY: &str = "no display";

/// Frames run and thrown away before each case is timed: shader compilation, first
/// use of memory, wgpu clearing a texture it hasn't seen written yet.
const WARMUP: usize = 5;

impl Bench<'_> {
    fn device(&self) -> &wgpu::Device {
        self.target.device()
    }

    /// Time `record`'s commands from submission until the GPU has finished them,
    /// `frames` times after warming up.
    fn time_gpu(&self, mut record: impl FnMut(&mut wgpu::CommandEncoder)) -> Result<Summary, String> {
        let mut v = Vec::with_capacity(self.frames);
        for i in 0..self.warmup + self.frames {
            let mut enc = self.device().create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            record(&mut enc);
            let started = Instant::now();
            let index = self.target.queue().submit(Some(enc.finish()));
            self.target.wait(index)?;
            if i >= self.warmup {
                v.push(started.elapsed());
            }
        }
        Ok(summarize(&v))
    }

    fn row(&mut self, section: &str, case: &str, mut fields: Value) {
        if let Value::Object(m) = &mut fields {
            m.insert("section".into(), section.into());
            m.insert("case".into(), case.into());
        }
        self.rows.push(fields);
    }

    fn heading(&mut self, title: &str, about: &str) {
        self.out.extend([format!("## {title}"), String::new(), about.into(), String::new()]);
    }

    fn texture(&self, w: u32, h: u32, label: &str) -> wgpu::Texture {
        self.texture_with(
            w,
            h,
            label,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        )
    }

    /// A `w` x `h` texture in the scanout format, for `usage`.
    fn texture_with(&self, w: u32, h: u32, label: &str, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device().create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage,
            view_formats: &[],
        })
    }

    /// Wait until the GPU has done everything submitted so far.
    fn finish(&self) -> Result<(), String> {
        let index = self.target.queue().submit(None);
        self.target.wait(index)
    }

    /// The display's card, to make dumb buffers and commit planes on, if there is
    /// a display.
    #[cfg(target_os = "linux")]
    fn card(&self) -> Option<&compositor::backend::kms::display::Card> {
        self.kms.as_deref().map(|d| d.card().0)
    }

    /// A scanout buffer the bench draws into, as a whole-screen texture (`copy_dst`
    /// adds COPY_DST), or `None` with no display.
    #[cfg(target_os = "linux")]
    fn scanout(&self, which: usize, copy_dst: bool) -> Result<Option<wgpu::Texture>, String> {
        self.alias(which, [0, 0, self.w, self.h], copy_dst)
    }

    #[cfg(not(target_os = "linux"))]
    fn scanout(&self, _which: usize, _copy_dst: bool) -> Result<Option<wgpu::Texture>, String> {
        Ok(None)
    }

    /// The rectangle `r` of bench buffer `which`, imported as a texture of its own
    /// (same memory, starting `y * pitch + x * 4` bytes in), or `None` with no
    /// display or no dma-buf import.
    #[cfg(target_os = "linux")]
    fn alias(&self, which: usize, [x, y, w, h]: Px, copy_dst: bool) -> Result<Option<wgpu::Texture>, String> {
        let Some(d) = self.kms.as_deref() else { return Ok(None) };
        if !self.target.dmabuf_import {
            return Ok(None);
        }
        let (fd, pitch) = d.export_buffers()?.into_iter().nth(self.buffers[which]).ok_or("no such buffer")?;
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if copy_dst {
            usage |= wgpu::TextureUsages::COPY_DST;
        }
        let offset = u64::from(y) * u64::from(pitch) + u64::from(x) * 4;
        self.target.import_dmabuf_texture(fd, w, h, pitch, offset, usage).map(Some)
    }

    #[cfg(not(target_os = "linux"))]
    fn alias(&self, _which: usize, _r: Px, _copy_dst: bool) -> Result<Option<wgpu::Texture>, String> {
        Ok(None)
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn has_scanout(&self) -> bool {
        self.kms.is_some() && self.target.dmabuf_import
    }

    // --- floor -------------------------------------------------------------------

    fn floor(&mut self) -> Result<(), String> {
        self.heading(
            "floor: a whole-screen pass with little or nothing in it",
            "GPU time from submission to done. \"Load\" keeps what the target holds (each \
             tile is read in, then written out); \"clear\" only writes. GB/s counts one \
             screen written, plus one read for a load: if a row's time is mostly that \
             traffic, the GB/s is the memory bandwidth the GPU gets.",
        );
        let (w, h) = (self.w, self.h);
        let screen = f64::from(w) * f64::from(h) * 4.0;
        let empty = self.time_gpu(|_| {})?;
        self.out.push(format!(
            "Submitting an empty command buffer and waiting for it: p50 {:.2} ms, p90 {:.2} ms",
            empty.p50, empty.p90
        ));
        self.out.push(String::new());
        self.row("floor", "empty submit", empty.json());

        let mut targets: Vec<(&str, wgpu::Texture)> = Vec::new();
        if let Some(t) = self.scanout(0, false)? {
            targets.push(("linear scanout buffer", t));
        }
        targets.push(("GPU-owned texture (tiled)", self.texture(w, h, "bench floor")));
        let full = [0, 0, w, h];
        let cases: [(&str, bool, Vec<Px>, f64); 6] = [
            ("clear", false, vec![], 1.0),
            ("load", true, vec![], 2.0),
            ("load + one 64x64 draw", true, vec![[256.min(w - 64), 128.min(h - 64), 64, 64]], 2.0),
            ("clear + one full-screen draw", false, vec![full], 1.0),
            ("load + one full-screen draw", true, vec![full], 2.0),
            ("clear + four full-screen draws", false, vec![full; 4], 1.0),
        ];
        self.out.push("| Case | Target | p50 | p90 | min | GB/s at p50 |".into());
        self.out.push("| --- | --- | --- | --- | --- | --- |".into());
        for (case, load, draws, screens) in &cases {
            for (name, texture) in &targets {
                let view = texture.create_view(&Default::default());
                let s = self.time_gpu(|enc| self.solid.pass(enc, &view, *load, draws, GREY))?;
                let rate = gbps(screen * screens, s.p50);
                self.out.push(format!(
                    "| {case} | {name} | {:.2} ms | {:.2} ms | {:.2} ms | {rate:.2} |",
                    s.p50, s.p90, s.min
                ));
                let mut j = s.json();
                j["target"] = (*name).into();
                j["gbps"] = round3(rate).into();
                self.row("floor", case, j);
            }
        }
        self.out.push(String::new());
        Ok(())
    }

    // --- rect --------------------------------------------------------------------

    fn rect(&mut self) -> Result<(), String> {
        self.heading(
            "rect: repainting one rectangle, by method",
            "GPU time (p50, then p90) to fill one rectangle of the screen. **Today:** a \
             whole-screen pass that loads every tile, with the draw scissored to the \
             rectangle. **Alias:** a render target that is only that rectangle of the \
             scanout buffer, so the pass covers its tiles alone; cleared, or loaded and \
             drawn over. **Scratch + copy:** clear and draw a texture the rectangle's size, \
             then copy it into the scanout buffer; and the copy alone. The alias needs a \
             display; without one, today's method and the copy go to a GPU-owned texture.",
        );
        let (w, h) = (self.w, self.h);
        let dest = match self.scanout(0, true) {
            Ok(Some(t)) => (t, "scanout buffer"),
            Ok(None) => (self.texture(w, h, "bench rect"), "GPU-owned texture"),
            Err(e) => {
                self.out.push(format!("Importing the scanout buffer for copying into failed ({e}); copying into a GPU-owned texture."));
                (self.texture(w, h, "bench rect"), "GPU-owned texture")
            }
        };
        let (dest, dest_name) = dest;
        let dest_view = dest.create_view(&Default::default());
        self.out.push(format!("Today's method and the copies draw into a {dest_name}."));
        self.out.push(String::new());
        self.out.push("| Rectangle | Screen | Today | Alias: clear | Alias: load + draw | Scratch + copy | Copy alone |".into());
        self.out.push("| --- | --- | --- | --- | --- | --- | --- |".into());
        let cell = |s: &Result<Summary, String>| match s {
            Ok(s) => format!("{:.2} / {:.2} ms", s.p50, s.p90),
            Err(e) if e == NO_DISPLAY => "n/a".into(),
            Err(e) => format!("failed: {e}"),
        };
        for r @ [x, y, rw, rh] in rect_sizes(w, h) {
            let share = f64::from(rw) * f64::from(rh) / (f64::from(w) * f64::from(h));
            let today = self.time_gpu(|enc| self.solid.pass(enc, &dest_view, true, &[r], GREY));
            let (alias_clear, alias_load) = match self.alias(0, r, false) {
                Ok(Some(t)) => {
                    let v = t.create_view(&Default::default());
                    let whole = [0, 0, rw, rh];
                    (
                        self.time_gpu(|enc| self.solid.pass(enc, &v, false, &[], GREY)),
                        self.time_gpu(|enc| self.solid.pass(enc, &v, true, &[whole], GREY)),
                    )
                }
                Ok(None) => (Err(NO_DISPLAY.into()), Err(NO_DISPLAY.into())),
                Err(e) => (Err(e.clone()), Err(e)),
            };
            let scratch = self.texture(rw, rh, "bench scratch");
            let scratch_view = scratch.create_view(&Default::default());
            let copy = |enc: &mut wgpu::CommandEncoder| {
                enc.copy_texture_to_texture(
                    scratch.as_image_copy(),
                    wgpu::TexelCopyTextureInfo {
                        texture: &dest,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
                )
            };
            let both = self.time_gpu(|enc| {
                self.solid.pass(enc, &scratch_view, false, &[[0, 0, rw, rh]], GREY);
                copy(enc);
            });
            let copy_alone = self.time_gpu(copy);
            self.out.push(format!(
                "| {rw}x{rh} at ({x},{y}) | {:.1}% | {} | {} | {} | {} | {} |",
                share * 100.0,
                cell(&today),
                cell(&alias_clear),
                cell(&alias_load),
                cell(&both),
                cell(&copy_alone)
            ));
            let case = format!("{rw}x{rh}");
            for (method, s) in [
                ("today", &today),
                ("alias clear", &alias_clear),
                ("alias load+draw", &alias_load),
                ("scratch+copy", &both),
                ("copy alone", &copy_alone),
            ] {
                let mut j = match s {
                    Ok(s) => s.json(),
                    Err(e) => json!({ "error": e }),
                };
                j["method"] = method.into();
                j["rect"] = json!(r);
                j["screen_share"] = round3(share).into();
                self.row("rect", &case, j);
            }
        }
        self.out.push(String::new());
        Ok(())
    }

    // --- alias-check -------------------------------------------------------------

    #[cfg(not(target_os = "linux"))]
    fn alias_check(&mut self) -> Result<(), String> {
        self.skip("alias-check", "needs a display (Linux, DRM)");
        Ok(())
    }

    fn skip(&mut self, section: &str, why: &str) {
        self.out.extend([format!("## {section}"), String::new(), format!("Skipped: {why}."), String::new()]);
        self.row(section, "skipped", json!({ "skipped": why }));
    }

    #[cfg(target_os = "linux")]
    fn alias_check(&mut self) -> Result<(), String> {
        if !self.has_scanout() {
            self.skip("alias-check", "needs a display whose buffers the GPU can import");
            return Ok(());
        }
        self.heading(
            "alias-check: do aliases and copies hit exactly the right pixels?",
            "The CPU fills a scanout buffer with one colour, the GPU paints one rectangle \
             red, and the CPU reads back each corner of it and the pixel just past each \
             edge. Rectangles at the corner, tile-aligned, 16-aligned, unaligned, odd-sized.",
        );
        let (w, h) = (self.w, self.h);
        let which = self.buffers[0];
        // Copies into a texture wgpu hasn't seen written would first clear all of it,
        // wiping the CPU's fill: clear the copy target once, so wgpu counts it written.
        let dest = self.scanout(0, true)?.ok_or("no scanout buffer")?;
        {
            let view = dest.create_view(&Default::default());
            self.time_once(|enc| self.solid.pass(enc, &view, false, &[], GREY))?;
        }
        self.out.push("| Rectangle | Offset (bytes) | Alias | Copy |".into());
        self.out.push("| --- | --- | --- | --- |".into());
        for r @ [x, y, rw, rh] in check_rects(w, h) {
            let probes = probe_points(r, w, h);
            let points: Vec<(u32, u32)> = probes.iter().map(|p| p.0).collect();
            // Alias: import the rectangle alone and clear it red.
            let alias = (|| -> Result<String, String> {
                let t = self.alias(0, r, false)?.ok_or("no scanout buffer")?;
                self.kms_mut().fill_buffer(which, SENTINEL)?;
                let view = t.create_view(&Default::default());
                self.time_once(|enc| self.solid.pass(enc, &view, false, &[], RED_COLOR))?;
                let got = self.kms_mut().read_pixels(which, &points)?;
                Ok(judge(&probes, &got))
            })()
            .unwrap_or_else(|e| format!("failed: {e}"));
            // Copy: a red texture the rectangle's size, copied in.
            let copy = (|| -> Result<String, String> {
                let scratch = self.texture(rw, rh, "bench check");
                let view = scratch.create_view(&Default::default());
                self.kms_mut().fill_buffer(which, SENTINEL)?;
                self.time_once(|enc| {
                    self.solid.pass(enc, &view, false, &[], RED_COLOR);
                    enc.copy_texture_to_texture(
                        scratch.as_image_copy(),
                        wgpu::TexelCopyTextureInfo {
                            texture: &dest,
                            mip_level: 0,
                            origin: wgpu::Origin3d { x, y, z: 0 },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d { width: rw, height: rh, depth_or_array_layers: 1 },
                    );
                })?;
                let got = self.kms_mut().read_pixels(which, &points)?;
                Ok(judge(&probes, &got))
            })()
            .unwrap_or_else(|e| format!("failed: {e}"));
            let pitch = self.pitch()?;
            let offset = u64::from(y) * u64::from(pitch) + u64::from(x) * 4;
            self.out.push(format!("| {rw}x{rh} at ({x},{y}) | {offset} | {alias} | {copy} |"));
            self.row(
                "alias-check",
                &format!("{rw}x{rh} at ({x},{y})"),
                json!({ "rect": r, "offset": offset, "alias": alias, "copy": copy }),
            );
        }
        self.out.push(String::new());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn kms_mut(&mut self) -> &mut Kms {
        self.kms.as_deref_mut().expect("checked by has_scanout")
    }

    #[cfg(target_os = "linux")]
    fn pitch(&self) -> Result<u32, String> {
        let d = self.kms.as_deref().ok_or("no display")?;
        Ok(d.export_buffers()?.into_iter().next().ok_or("no buffers")?.1)
    }

    /// Run `record`'s commands once and wait for them.
    #[cfg(target_os = "linux")]
    fn time_once(&self, record: impl FnOnce(&mut wgpu::CommandEncoder)) -> Result<(), String> {
        let mut enc = self.device().create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        record(&mut enc);
        let index = self.target.queue().submit(Some(enc.finish()));
        self.target.wait(index)
    }

    // --- scene -------------------------------------------------------------------

    /// The view the compositor's renderer draws into for bench buffer `which`.
    fn frame_target(&self, which: usize) -> Result<wgpu::Texture, String> {
        Ok(match self.scanout(which, false)? {
            Some(t) => t,
            None => self.texture(self.w, self.h, "bench frame"),
        })
    }

    /// Draw `scene` with `damage` `frames` times through the compositor's renderer.
    /// Returns (draw list, encode, GPU, whole) summaries and the last frame's stats.
    /// With `aliases`, each frame is drawn through them instead (`render_aliased`, as
    /// the compositor draws a partial frame), `damage` unused.
    fn time_frames(
        &mut self,
        scene: &Scene,
        view: &wgpu::TextureView,
        damage: Option<Rect>,
        aliases: Option<&[Alias]>,
    ) -> Result<([Summary; 4], compositor::render::FrameStats), String> {
        let (mut list_t, mut enc_t, mut gpu_t, mut all_t) = (vec![], vec![], vec![], vec![]);
        let mut stats = Default::default();
        let damage = damage.map(|r| vec![r]);
        for i in 0..self.warmup + self.frames {
            let started = Instant::now();
            let list = scene.draw_list();
            let listed = started.elapsed();
            stats = match aliases {
                Some(a) => self.target.render_aliased(a, (self.w, self.h), &list, 1.0, Rgba::BLACK)?,
                None => self.target.render_to(
                    view,
                    (self.w, self.h),
                    &list,
                    1.0,
                    Rgba::BLACK,
                    damage.as_deref(),
                )?,
            };
            if i >= self.warmup {
                list_t.push(listed);
                enc_t.push(self.target.timing.encode);
                gpu_t.push(self.target.timing.gpu);
                all_t.push(started.elapsed());
            }
        }
        Ok(([summarize(&list_t), summarize(&enc_t), summarize(&gpu_t), summarize(&all_t)], stats))
    }

    fn scene(&mut self) -> Result<(), String> {
        self.heading(
            "scene: the compositor's renderer, one damage rectangle of each size",
            "The demo desktop, unchanged between frames, redrawn within one damage \
             rectangle (or all of it) through `render_to`, as the compositor does. CPU: \
             building the draw list, then encoding (text preparation included). GPU: from \
             submission to done. Whole: all of it. **Alias:** the same frame drawn as the \
             compositor now draws a partial frame, through aliases of the scanout buffer \
             (the rectangle's x rounded down to a multiple of 16), cleared and drawn \
             whole; import is the time to import them, once (the compositor keeps them). \
             \"whole frame\" where rounding leaves most of the screen, which the \
             compositor draws as a full frame.",
        );
        let texture = self.frame_target(0)?;
        let view = texture.create_view(&Default::default());
        self.out.push("| Windows | Damage | Screen | Draw list | Encode | GPU p50 | GPU p90 | Whole p50 | Quads | Texts | Alias: encode | Alias: GPU p50 | Alias: GPU p90 | Alias: whole p50 | Alias: import |".into());
        self.out.push(
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"
                .into(),
        );
        let (w, h) = (self.w, self.h);
        for windows in [0, 20] {
            let mut scene = Scene::new();
            scene.apply_all(compositor::demo::build(w as f32, h as f32, windows));
            let mut damages: Vec<Option<Px>> = rect_sizes(w, h).into_iter().map(Some).collect();
            damages.push(None);
            for d in damages {
                let rect =
                    d.map(|[x, y, rw, rh]| Rect { x: x as f32, y: y as f32, w: rw as f32, h: rh as f32 });
                let ([list, enc, gpu, all], stats) = self.time_frames(&scene, &view, rect, None)?;
                let via = match d {
                    Some(r) => self.time_aliased(&scene, &view, r)?,
                    None => Aliased::Skipped("full frame"),
                };
                let (label, share) = match d {
                    Some([x, y, rw, rh]) => {
                        (format!("{rw}x{rh} at ({x},{y})"), f64::from(rw * rh) / f64::from(w * h))
                    }
                    None => ("none (full frame)".into(), 1.0),
                };
                let via_cells = match &via {
                    Aliased::Timed { encode, gpu, whole, import } => format!(
                        "{:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms",
                        encode.p50,
                        gpu.p50,
                        gpu.p90,
                        whole.p50,
                        import.as_secs_f64() * 1000.0
                    ),
                    Aliased::Skipped(why) => format!("{why} | | | | "),
                };
                self.out.push(format!(
                    "| {windows} | {label} | {:.1}% | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {} | {} | {via_cells} |",
                    share * 100.0,
                    list.p50,
                    enc.p50,
                    gpu.p50,
                    gpu.p90,
                    all.p50,
                    stats.quads,
                    stats.texts
                ));
                self.row(
                    "scene",
                    &format!("{windows} windows, {label}"),
                    json!({ "windows": windows, "damage": d, "screen_share": round3(share),
                            "draw_list": list.json(), "encode": enc.json(), "gpu": gpu.json(), "whole": all.json(),
                            "quads": stats.quads, "texts": stats.texts, "nodes": scene.len(),
                            "alias": via.json() }),
                );
            }
        }
        self.out.push(String::new());
        Ok(())
    }

    /// Time `scene` drawn within `r` through aliases of bench buffer 0, as the
    /// compositor draws a partial frame.
    fn time_aliased(&mut self, scene: &Scene, view: &wgpu::TextureView, r: Px) -> Result<Aliased, String> {
        if !self.has_scanout() {
            return Ok(Aliased::Skipped(NO_DISPLAY));
        }
        let Some(rects) = alias::plan(&[r], (self.w, self.h)) else {
            return Ok(Aliased::Skipped("whole frame"));
        };
        let started = Instant::now();
        let mut textures = Vec::with_capacity(rects.len());
        for &a in &rects {
            textures.push(self.alias(0, a, false)?.ok_or("no scanout buffer")?);
        }
        let import = started.elapsed();
        let views: Vec<wgpu::TextureView> =
            textures.iter().map(|t| t.create_view(&Default::default())).collect();
        let through: Vec<Alias> =
            rects.iter().zip(&views).map(|(&rect, view)| Alias { rect, view }).collect();
        let ([_, encode, gpu, whole], _) = self.time_frames(scene, view, None, Some(&through))?;
        Ok(Aliased::Timed { encode, gpu, whole, import })
    }

    // --- complexity --------------------------------------------------------------

    fn complexity(&mut self) -> Result<(), String> {
        self.heading(
            "complexity: full frames with more windows, and animated frames",
            "Whole-screen frames of the demo desktop with 0 to 40 windows, unchanged \
             between frames; then 20 windows with the front one sliding and the HUD text \
             changing every frame (so text is shaped again), drawn whole and with region \
             damage. p50s.",
        );
        let texture = self.frame_target(0)?;
        let view = texture.create_view(&Default::default());
        let (w, h) = (self.w, self.h);
        self.out
            .push("| Scene | Nodes | Draw list | Encode | GPU | Whole | Quads | Texts | Redrawn |".into());
        self.out.push("| --- | --- | --- | --- | --- | --- | --- | --- | --- |".into());
        for windows in [0, 5, 10, 20, 40] {
            let mut scene = Scene::new();
            scene.apply_all(compositor::demo::build(w as f32, h as f32, windows));
            let ([list, enc, gpu, all], stats) = self.time_frames(&scene, &view, None, None)?;
            self.out.push(format!(
                "| {windows} windows, still | {} | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {} | {} | 100% |",
                scene.len(),
                list.p50,
                enc.p50,
                gpu.p50,
                all.p50,
                stats.quads,
                stats.texts
            ));
            self.row(
                "complexity",
                &format!("{windows} windows, still"),
                json!({ "windows": windows, "nodes": scene.len(), "draw_list": list.json(), "encode": enc.json(),
                        "gpu": gpu.json(), "whole": all.json(), "quads": stats.quads, "texts": stats.texts }),
            );
        }
        for damage in [false, true] {
            let mut scene = Scene::new();
            scene.apply_all(compositor::demo::build(w as f32, h as f32, 20));
            let mut tracker = DamageTracker::new(1);
            let (mut list_t, mut enc_t, mut gpu_t, mut all_t, mut redrawn) =
                (vec![], vec![], vec![], vec![], vec![]);
            let mut stats = Default::default();
            let screen = (w as f32, h as f32);
            for i in 0..self.warmup + self.frames {
                animate(&mut scene, i, &format!("bench frame {i}"));
                let started = Instant::now();
                let list = scene.draw_list();
                let listed = started.elapsed();
                tracker.next_frame(&list, screen);
                let region = if damage { tracker.region_for(0, screen) } else { None };
                stats = self.target.render_to(&view, (w, h), &list, 1.0, Rgba::BLACK, region.as_deref())?;
                tracker.drew(0);
                if i >= self.warmup {
                    list_t.push(listed);
                    enc_t.push(self.target.timing.encode);
                    gpu_t.push(self.target.timing.gpu);
                    all_t.push(started.elapsed());
                    redrawn
                        .push(region.map_or(1.0, |r| {
                            r.iter().map(|r| r.area()).sum::<f32>() / (screen.0 * screen.1)
                        }));
                }
            }
            let (list, enc, gpu, all) =
                (summarize(&list_t), summarize(&enc_t), summarize(&gpu_t), summarize(&all_t));
            let share = redrawn.iter().sum::<f32>() / redrawn.len().max(1) as f32;
            let case = if damage {
                "20 windows, animated, region damage"
            } else {
                "20 windows, animated, full frames"
            };
            self.out.push(format!(
                "| {case} | {} | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {} | {} | {:.1}% |",
                scene.len(),
                list.p50,
                enc.p50,
                gpu.p50,
                all.p50,
                stats.quads,
                stats.texts,
                share * 100.0
            ));
            self.row(
                "complexity",
                case,
                json!({ "windows": 20, "nodes": scene.len(), "draw_list": list.json(), "encode": enc.json(), "gpu": gpu.json(),
                        "whole": all.json(), "quads": stats.quads, "texts": stats.texts, "redrawn": round3(f64::from(share)) }),
            );
        }
        self.out.push(String::new());
        Ok(())
    }

    // --- pipeline ----------------------------------------------------------------

    fn pipeline(&mut self) -> Result<(), String> {
        self.heading(
            "pipeline: waiting for the GPU every frame, or overlapping",
            "The animated 20-window desktop drawn into two buffers in turn, with no page \
             flips, as fast as it goes. **Serial:** encode, submit, wait for the GPU (as \
             the compositor does). **Overlapped:** submit, then build and encode the next \
             frame while the GPU draws this one, waiting only before a buffer is reused. \
             If overlapping is much faster, the CPU and GPU parts are both big.",
        );
        let frames = self.frames.max(120);
        let textures = [self.frame_target(0)?, self.frame_target(1)?];
        let views: Vec<wgpu::TextureView> =
            textures.iter().map(|t| t.create_view(&Default::default())).collect();
        let (w, h) = (self.w, self.h);
        let screen = (w as f32, h as f32);
        self.out.push("| Frames | Mode | ms a frame | fps |".into());
        self.out.push("| --- | --- | --- | --- |".into());
        for damage in [true, false] {
            for overlapped in [false, true] {
                let mut scene = Scene::new();
                scene.apply_all(compositor::demo::build(w as f32, h as f32, 20));
                let mut tracker = DamageTracker::new(2);
                let mut pending: Option<wgpu::SubmissionIndex> = None;
                let mut started = Instant::now();
                for i in 0..self.warmup + frames {
                    if i == self.warmup {
                        if let Some(p) = pending.take() {
                            self.target.wait(p)?;
                        }
                        started = Instant::now();
                    }
                    let buffer = i % 2;
                    animate(&mut scene, i, &format!("bench frame {i}"));
                    let list = scene.draw_list();
                    tracker.next_frame(&list, screen);
                    let region = if damage { tracker.region_for(buffer, screen) } else { None };
                    if overlapped {
                        let (_, index) = self.target.submit_to(
                            &views[buffer],
                            (w, h),
                            &list,
                            1.0,
                            Rgba::BLACK,
                            region.as_deref(),
                        );
                        // The frame before used the other buffer; wait for it only now,
                        // after this one has been encoded, so the next frame may reuse it.
                        if let Some(p) = pending.replace(index) {
                            self.target.wait(p)?;
                        }
                    } else {
                        self.target.render_to(
                            &views[buffer],
                            (w, h),
                            &list,
                            1.0,
                            Rgba::BLACK,
                            region.as_deref(),
                        )?;
                    }
                    tracker.drew(buffer);
                }
                if let Some(p) = pending.take() {
                    self.target.wait(p)?;
                }
                let per = started.elapsed().as_secs_f64() * 1000.0 / frames as f64;
                let kind = if damage { "region damage" } else { "full frames" };
                let mode = if overlapped { "overlapped" } else { "serial" };
                self.out.push(format!("| {kind} | {mode} | {per:.2} | {:.1} |", 1000.0 / per));
                self.row(
                    "pipeline",
                    &format!("{kind}, {mode}"),
                    json!({ "ms_per_frame": round3(per), "frames": frames }),
                );
            }
        }
        self.out.push(String::new());
        Ok(())
    }

    // --- memory ------------------------------------------------------------------

    fn memory(&mut self) -> Result<(), String> {
        self.heading(
            "memory: what the bus does for the CPU and for uploads",
            "One screen's worth of bytes each time, five times; the best run.",
        );
        let (w, h) = (self.w, self.h);
        let bytes = (w * h * 4) as usize;
        let best = |v: &[Duration]| v.iter().min().copied().unwrap_or_default().as_secs_f64() * 1000.0;
        self.out.push("| Operation | Best | MB/s |".into());
        self.out.push("| --- | --- | --- |".into());
        let record = |b: &mut Self, name: &str, ms: f64| {
            let mbs = bytes as f64 / 1e6 / (ms / 1000.0);
            b.out.push(format!("| {name} | {ms:.2} ms | {mbs:.0} |"));
            b.row("memory", name, json!({ "best_ms": round3(ms), "mb_per_s": mbs.round() }));
        };

        let src = vec![0x5au8; bytes];
        let mut dst = vec![0u8; bytes];
        let mut v = vec![];
        for _ in 0..5 {
            let t = Instant::now();
            dst.copy_from_slice(&src);
            std::hint::black_box(&mut dst);
            v.push(t.elapsed());
        }
        record(self, "CPU copy, ordinary memory", best(&v));

        #[cfg(target_os = "linux")]
        if self.kms.is_some() {
            let which = self.buffers[0];
            let mut v = vec![];
            for _ in 0..5 {
                let t = Instant::now();
                self.kms_mut().fill_buffer(which, SENTINEL)?;
                v.push(t.elapsed());
            }
            record(self, "CPU fill of a scanout buffer (its padding rows too)", best(&v));
        }

        let texture = self.texture(w, h, "bench upload");
        let mut v = vec![];
        for _ in 0..5 {
            let t = Instant::now();
            self.target.queue().write_texture(
                texture.as_image_copy(),
                &src,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            let index = self.target.queue().submit(None);
            self.target.wait(index)?;
            v.push(t.elapsed());
        }
        record(self, "GPU upload (write_texture, tiled texture)", best(&v));
        self.out.push(String::new());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries() {
        let v: Vec<Duration> = (1..=10).map(Duration::from_millis).collect();
        let s = summarize(&v);
        assert_eq!((s.min, s.mean), (1.0, 5.5));
        assert_eq!(s.p50.round(), 6.0);
        assert_eq!(s.p90, 9.0);
        assert_eq!(summarize(&[]), Summary { p50: 0.0, p90: 0.0, min: 0.0, mean: 0.0 });
    }

    #[test]
    fn rect_sizes_fit_and_grow() {
        let rects = rect_sizes(3440, 1440);
        assert_eq!(rects.first(), Some(&[256, 128, 64, 64]));
        assert_eq!(rects.last(), Some(&[0, 0, 3440, 1440]));
        for [x, y, w, h] in &rects {
            assert!(x + w <= 3440 && y + h <= 1440, "{x},{y} {w}x{h}");
            assert_eq!(x % 64, 0);
            assert_eq!(y % 64, 0);
        }
        // On a small screen the big ones clamp to it and aren't repeated.
        let small = rect_sizes(640, 480);
        assert_eq!(small.last(), Some(&[0, 0, 640, 480]));
        assert!(small.windows(2).all(|p| p[0][2] * p[0][3] <= p[1][2] * p[1][3]), "{small:?}");
        let mut dedup = small.clone();
        dedup.dedup();
        assert_eq!(dedup, small);
    }

    #[test]
    fn check_rects_fit() {
        assert_eq!(check_rects(3440, 1440).len(), 5);
        assert_eq!(check_rects(100, 60), [[1, 1, 61, 33]]);
        assert!(check_rects(50, 30).is_empty());
    }

    #[test]
    fn probes_look_inside_and_just_outside() {
        let p = probe_points([13, 7, 100, 50], 200, 100);
        let points: Vec<_> = p.iter().map(|(pt, inside, _)| (*pt, *inside)).collect();
        assert_eq!(
            points,
            [
                ((13, 7), true),
                ((112, 56), true),
                ((12, 7), false),
                ((13, 6), false),
                ((113, 56), false),
                ((112, 57), false)
            ]
        );
        // At the corner there's nothing to the left or above.
        assert_eq!(probe_points([0, 0, 10, 10], 10, 10).len(), 2);
    }

    #[test]
    fn judging() {
        let p = probe_points([1, 1, 2, 2], 4, 4);
        let good: Vec<u32> =
            p.iter().map(|(_, inside, _)| if *inside { 0xff00_0000 | RED } else { SENTINEL }).collect();
        assert_eq!(judge(&p, &good), "ok");
        let mut bad = good.clone();
        bad[2] = RED;
        assert_eq!(judge(&p, &bad), "left of it (0,1) is ff0000, not untouched");
    }

    #[test]
    fn bandwidth() {
        assert_eq!(gbps(2e9, 1000.0), 2.0);
        assert_eq!(gbps(1.0, 0.0), 0.0);
    }

    /// The whole bench on whatever GPU this machine has, with no display and few
    /// frames: every section runs (or says it's skipped) and the JSON is written.
    /// Needs a GPU adapter, so it's ignored by default:
    /// `cargo test -p kms-probe -- --ignored`.
    #[test]
    #[ignore]
    fn runs_without_a_display() {
        let json = std::env::temp_dir().join(format!("kms-probe-bench-{}.json", std::process::id()));
        let o = Options::parse(
            [
                "--bench",
                "--no-display",
                "--frames",
                "3",
                "--mode",
                "640x480",
                "--json",
                json.to_str().unwrap(),
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        let out = run(&o).unwrap().join("\n");
        assert!(!out.contains("failed"), "{out}");
        for s in SECTIONS {
            assert!(out.contains(&format!("## {s}")), "no {s} section in\n{out}");
        }
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&json).unwrap()).unwrap();
        assert!(doc["rows"].as_array().unwrap().len() > 20);
        let _ = std::fs::remove_file(json);
    }
}
