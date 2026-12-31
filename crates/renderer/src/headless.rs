//! Offscreen rendering: draw a scene into a texture and read it back.
//!
//! Used for screenshots (`compositor --screenshot out.png`) and, later, for the
//! golden-image tests described in the plan's testing strategy.

use crate::gpu_work::{self, GpuWork};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::render::{FrameStats, Renderer};
use crate::scene::{DrawList, Rect, Rgba};

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 (sRGB).
    pub pixels: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2], self.pixels[i + 3]]
    }

    /// The part of the image inside `rect` (in pixels), kept within the image.
    pub fn crop(&self, rect: Rect) -> Image {
        let x0 = (rect.x.max(0.0) as u32).min(self.width);
        let y0 = (rect.y.max(0.0) as u32).min(self.height);
        let x1 = ((rect.x + rect.w).max(0.0).ceil() as u32).clamp(x0, self.width);
        let y1 = ((rect.y + rect.h).max(0.0).ceil() as u32).clamp(y0, self.height);
        let mut pixels = Vec::with_capacity(((x1 - x0) * (y1 - y0) * 4) as usize);
        for y in y0..y1 {
            let row = ((y * self.width + x0) * 4) as usize;
            pixels.extend_from_slice(&self.pixels[row..row + ((x1 - x0) * 4) as usize]);
        }
        Image { width: x1 - x0, height: y1 - y0, pixels }
    }

    pub fn save_png(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        self.write_png(std::fs::File::create(path)?)
    }

    /// Write it as a PNG to `out`.
    pub fn write_png(&self, out: impl std::io::Write) -> Result<(), Box<dyn std::error::Error>> {
        let mut file = std::io::BufWriter::new(out);
        let mut enc = png::Encoder::new(&mut file, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        // Finished and flushed here, as errors are lost when they're dropped.
        let mut png = enc.write_header()?;
        png.write_image_data(&self.pixels)?;
        png.finish()?;
        std::io::Write::flush(&mut file)?;
        Ok(())
    }
}

/// Render `list` at `width` x `height` logical pixels times `scale`. Take
/// the list from [`crate::desktop::Desktop::draw_list`], as the backends do, so
/// it's laid out and carries images' pixels.
pub fn render(list: &DrawList, width: u32, height: u32, scale: f32) -> Result<Image, String> {
    render_as(list, width, height, scale, false)
}

/// The tallest page [`html_page`] draws, px: longer pages are cut off there.
pub const PAGE_MAX_HEIGHT: u32 = 8192;

/// `doc`, a simple HTML tree as JSON (see [`crate::html`]), drawn on white as
/// Mail's reading pane draws it in an `html` node `width` pixels wide: the
/// page's top `max_height` pixels (at most [`PAGE_MAX_HEIGHT`]), or all of it
/// if it's shorter. Pictures aren't loaded, so they show as
/// their placeholders. For comparing the drawing with a browser's
/// (`html-compare`) and with checked-in snapshots.
pub fn html_page(doc: &serde_json::Value, width: u32, max_height: u32) -> Result<Image, String> {
    use protocol::{NodeKind, SceneOp};

    // A tree the caller made (a tool's, a test's): as first-party as it says.
    let parsed = crate::html::parse_as(doc.clone(), simplehtml::Profile::FirstParty)?;
    // Laid out with the fonts it's drawn with, so text takes the room it was given
    // whichever font it's found in. How tall the target is comes from the layout.
    let mut target = Offscreen::new(1, 1, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    let mut fonts = crate::fonts::like(target.fonts());
    let laid = crate::html::lay_out(
        &parsed,
        width as f32,
        &|_| None,
        &mut fonts,
        &mut crate::html::Cache::default(),
        &mut Default::default(),
    );
    let height = (laid.height.ceil() as u32).clamp(1, max_height.clamp(1, PAGE_MAX_HEIGHT));
    let props = |v: serde_json::Value| v.as_object().cloned().unwrap_or_default();
    let mut scene = crate::scene::Scene::new();
    scene.apply_all([
        SceneOp::Create {
            id: 1,
            kind: NodeKind::Vstack,
            props: props(serde_json::json!({"x": 0, "y": 0, "w": width, "h": height})),
        },
        SceneOp::Insert { parent: crate::scene::ROOT, child: 1, index: usize::MAX },
        SceneOp::Create {
            id: 2,
            kind: NodeKind::Html,
            props: props(serde_json::json!({"doc": doc, "firstParty": true})),
        },
        SceneOp::Insert { parent: 1, child: 2, index: usize::MAX },
    ]);
    crate::layout::Layout::new(fonts).run(&mut scene);
    target.resize(width, height);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    target.render(&scene.draw_list(), 1.0, Rgba([255, 255, 255, 255]), None, |row| {
        pixels.extend_from_slice(row)
    })?;
    Ok(Image { width, height, pixels })
}

/// [`render`], drawn buffered (see [`crate::buffered`]) or not.
pub fn render_as(
    list: &DrawList,
    width: u32,
    height: u32,
    scale: f32,
    buffered: bool,
) -> Result<Image, String> {
    render_tinted(list, width, height, scale, buffered, None)
}

/// [`render`], with dark text drawn heavier by `weight` ([`crate::curves::boost`]).
pub fn render_weighted(
    list: &DrawList,
    width: u32,
    height: u32,
    scale: f32,
    weight: f32,
) -> Result<Image, String> {
    let (pw, ph) = ((width as f32 * scale) as u32, (height as f32 * scale) as u32);
    let mut target = Offscreen::new(pw, ph, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    target.set_text_weight(weight);
    let mut pixels = Vec::with_capacity((pw * ph * 4) as usize);
    target.render(list, scale, Rgba::BLACK, None, |row| pixels.extend_from_slice(row))?;
    Ok(Image { width: pw, height: ph, pixels })
}

/// [`render_as`], through the screen's colour matrix (see [`crate::night`]).
pub fn render_tinted(
    list: &DrawList,
    width: u32,
    height: u32,
    scale: f32,
    buffered: bool,
    tint: Option<crate::night::Matrix>,
) -> Result<Image, String> {
    let (pw, ph) = ((width as f32 * scale) as u32, (height as f32 * scale) as u32);
    let mut target = Offscreen::new(pw, ph, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    target.set_buffered(buffered);
    target.set_tint(tint);
    let mut pixels = Vec::with_capacity((pw * ph * 4) as usize);
    target.render(list, scale, Rgba::BLACK, None, |row| pixels.extend_from_slice(row))?;
    Ok(Image { width: pw, height: ph, pixels })
}

/// A long-lived offscreen render target with a CPU readback buffer.
///
/// The KMS backend's copy path (lavapipe, or any GPU without dmabuf export) renders
/// here each frame and copies the rows into a scanout dumb buffer. Pick
/// `Bgra8UnormSrgb` for that: its byte order is DRM's `XRGB8888` on little-endian.
pub struct Offscreen {
    pub adapter: wgpu::AdapterInfo,
    /// Where the last [`Offscreen::render`] or [`Offscreen::render_to`] spent its time.
    pub timing: FrameTiming,
    /// Where the last [`Offscreen::render_aside_in`] or
    /// [`Offscreen::render_aside_aliased`] spent its time.
    pub aside_timing: FrameTiming,
    /// The device can import dma-bufs, so it can render into scanout buffers.
    pub dmabuf_import: bool,
    /// Return from [`Offscreen::render_to`] and [`Offscreen::render_aliased`]
    /// once the frame is submitted, not drawn, leaving a fence to give the display
    /// with it ([`Offscreen::take_fence`]). Their gpu timing is then 0, or as long as
    /// the driver took to submit it. Where [`Offscreen::fences_frames`] says no, they
    /// wait all the same.
    pub skip_gpu_wait: bool,
    #[cfg(target_os = "linux")]
    fence: Option<crate::frame_fence::FrameFence>,
    /// The last frame's fence, until taken.
    #[cfg(target_os = "linux")]
    frame_fence: Option<std::os::fd::OwnedFd>,
    /// For what's drawn aside: a semaphore of its own, as the frame drawn after it has
    /// to be fenced too.
    #[cfg(target_os = "linux")]
    aside_fence: Option<crate::frame_fence::FrameFence>,
    /// A submission that signals `aside_fence` was made, and its fence not taken yet.
    #[cfg(target_os = "linux")]
    aside_staged: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    readback: wgpu::Buffer,
    renderer: Renderer,
    width: u32,
    height: u32,
    padded_row: u32,
}

/// The three parts of one offscreen frame on the copy path.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTiming {
    /// The CPU recording the frame's GPU commands, text shaping included, and, but
    /// on the copy path and aside, submitting them.
    pub encode: Duration,
    /// Of `encode`: the calls that had the driver do something.
    pub work: GpuWork,
    /// From submitting them until the GPU has drawn the frame, copied it into the
    /// readback buffer, and the buffer is mapped. With [`Offscreen::skip_gpu_wait`]
    /// that's `fence`, and wgpu tidying up after earlier frames.
    pub gpu: Duration,
    /// Of `gpu`: getting the frame's fence, which waits until the driver has handed
    /// the frame to the kernel.
    pub fence: Duration,
    /// The CPU reading the mapped buffer, row by row, into the caller.
    pub read: Duration,
}

impl Offscreen {
    /// `width` and `height` are physical pixels.
    pub fn new(width: u32, height: u32, format: wgpu::TextureFormat) -> Result<Offscreen, String> {
        pollster::block_on(Self::new_async(width, height, format))
    }

    async fn new_async(width: u32, height: u32, format: wgpu::TextureFormat) -> Result<Offscreen, String> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        desc.backends = backends(wgpu::Backends::from_env());
        let instance = wgpu::Instance::new(desc);
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions::default())
            .await
            .map_err(|e| format!("no GPU adapter: {e}"))?;
        let desc = wgpu::DeviceDescriptor {
            // Rendering straight into KMS scanout buffers (direct scanout) needs
            // dma-buf import, and 10-bit video 16-bit textures; ask for them wherever
            // the driver has them.
            required_features: adapter.features()
                & (wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF
                    | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM),
            // lavapipe, V3DV and virgl all need the conservative limits.
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            // Small memory blocks (8 to 64 MB, not 128 to 256): on a Pi 4 the driver
            // takes ~200 ms to hand over a big new one, which froze a resize drag
            // when the buffered compositor made a window a bigger texture. A small
            // one takes ~20 ms, and frames cost the same.
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        let opened = crate::frame_fence::open_device(&adapter, &desc);
        #[cfg(not(target_os = "linux"))]
        let opened = None;
        let (device, queue) = match opened {
            Some(opened) => opened,
            None => adapter.request_device(&desc).await.map_err(|e| format!("request_device: {e}"))?,
        };
        let (texture, view, readback, padded_row) = Self::target(&device, width, height, format);
        let renderer = Renderer::new(&device, &queue, format);
        Ok(Offscreen {
            adapter: adapter.get_info(),
            timing: FrameTiming::default(),
            aside_timing: FrameTiming::default(),
            dmabuf_import: device.features().contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF),
            skip_gpu_wait: false,
            #[cfg(target_os = "linux")]
            fence: crate::frame_fence::FrameFence::new(&device),
            #[cfg(target_os = "linux")]
            frame_fence: None,
            #[cfg(target_os = "linux")]
            aside_fence: crate::frame_fence::FrameFence::new(&device),
            #[cfg(target_os = "linux")]
            aside_staged: false,
            device,
            queue,
            texture,
            view,
            readback,
            renderer,
            width,
            height,
            padded_row,
        })
    }

    /// Tests: a texture like this target's, standing in for a scanout buffer, its
    /// view, and a readback buffer for it with its padded row.
    #[cfg(any(test, feature = "checks"))]
    pub fn stand_in(&self) -> (wgpu::Texture, wgpu::TextureView, wgpu::Buffer, u32) {
        let format = self.texture.format();
        Self::target(&self.device, self.width, self.height, format)
    }

    /// Tests: read back a [`Offscreen::stand_in`], tightly packed rows.
    #[cfg(any(test, feature = "checks"))]
    pub fn read_stand_in(
        &self,
        texture: &wgpu::Texture,
        readback: &wgpu::Buffer,
        padded_row: u32,
    ) -> Vec<u8> {
        let (w, h) = (self.width, self.height);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        {
            let data = slice.get_mapped_range().unwrap();
            for r in data.chunks(padded_row as usize) {
                out.extend_from_slice(&r[..(w * 4) as usize]);
            }
        }
        readback.unmap();
        out
    }

    /// See [`Renderer::fonts`].
    pub fn fonts(&self) -> &glyphon::FontSystem {
        self.renderer.fonts()
    }

    /// Draw buffered from now on, or not: see [`Renderer::set_buffered`].
    pub fn set_buffered(&mut self, on: bool) {
        self.renderer.set_buffered(on);
    }

    pub fn buffered(&self) -> bool {
        self.renderer.buffered()
    }

    /// See [`Renderer::set_tint`].
    pub fn set_tint(&mut self, m: Option<crate::night::Matrix>) {
        self.renderer.set_tint(m);
    }

    pub fn tint(&self) -> Option<crate::night::Matrix> {
        self.renderer.tint()
    }

    /// See [`Renderer::set_curve_overlay`].
    pub fn set_curve_overlay(&mut self, on: bool) {
        self.renderer.set_curve_overlay(on);
    }

    /// See [`Renderer::set_curve_threshold`].
    pub fn set_curve_threshold(&mut self, px: f32) {
        self.renderer.set_curve_threshold(px);
    }

    /// See [`Renderer::set_text_weight`].
    pub fn set_text_weight(&mut self, weight: f32) {
        self.renderer.set_text_weight(weight);
    }

    pub fn text_weight(&self) -> f32 {
        self.renderer.text_weight()
    }

    pub fn curve_overlay(&self) -> bool {
        self.renderer.curve_overlay()
    }

    pub fn curve_threshold(&self) -> f32 {
        self.renderer.curve_threshold()
    }

    /// Glyphs cached for curve text, and the bytes their textures take.
    pub fn curve_cache(&self) -> (usize, u64) {
        self.renderer.curve_cache()
    }

    /// See [`Renderer::set_still_curves`].
    pub fn set_still_curves(&mut self, on: bool) {
        self.renderer.set_still_curves(on);
    }

    /// See [`Renderer::still_curves`].
    pub fn still_curves(&self) -> (u64, usize) {
        self.renderer.still_curves()
    }

    /// See [`Renderer::set_curve_probe`].
    pub fn set_curve_probe(&mut self, probe: u32, density: f32) {
        self.renderer.set_curve_probe(&self.device, probe, density);
    }

    /// See [`Renderer::curve_band_stats`].
    pub fn curve_band_stats(&self) -> (f32, usize) {
        self.renderer.curve_band_stats()
    }

    /// See [`Renderer::set_occlusion`].
    pub fn set_occlusion(&mut self, on: bool) {
        self.renderer.set_occlusion(on);
    }

    /// See [`Renderer::set_plain_quads`].
    pub fn set_plain_quads(&mut self, on: bool) {
        self.renderer.set_plain_quads(on);
    }

    /// See [`Renderer::set_transparent_backdrop`].
    pub fn set_transparent_backdrop(&mut self, on: bool) {
        self.renderer.set_transparent_backdrop(on);
    }

    /// See [`Renderer::groups`].
    pub fn groups(&self) -> (u64, usize) {
        self.renderer.groups()
    }

    /// See [`Renderer::set_transparent_backdrop`].
    pub fn transparent_backdrop(&self) -> bool {
        self.renderer.transparent_backdrop()
    }

    /// See [`Renderer::set_backdrop_cache`].
    pub fn set_backdrop_cache(&mut self, on: bool) {
        self.renderer.set_backdrop_cache(on);
    }

    /// See [`Renderer::set_solid_insides`].
    pub fn set_solid_insides(&mut self, on: bool) {
        self.renderer.set_solid_insides(on);
    }

    /// How to draw while buffered: see [`crate::render::Buffering`].
    pub fn set_buffering(&mut self, b: crate::render::Buffering) {
        self.renderer.set_buffering(b);
    }

    /// See [`Renderer::take_layer_gpu`].
    pub fn take_layer_gpu(&mut self) -> Duration {
        self.renderer.take_layer_gpu()
    }

    /// See [`Renderer::buffer_bytes`].
    pub fn buffer_bytes(&self) -> u64 {
        self.renderer.buffer_bytes()
    }

    /// [`Renderer::gpu_memory`], with the texture frames are drawn into when they
    /// don't go straight to the display, and the buffer they're read back through,
    /// under `display`.
    pub fn gpu_memory(&self) -> protocol::scene::CompositorGpuMemory {
        let held = self.renderer.gpu_memory();
        let own = crate::render::rgba_bytes((self.width, self.height)) + self.readback.size();
        protocol::scene::CompositorGpuMemory { display: held.display + own, ..held }
    }

    /// See [`Renderer::effect_bytes`].
    pub fn effect_bytes(&self) -> u64 {
        self.renderer.effect_bytes()
    }

    /// See [`Renderer::buffer_bytes_by_root`].
    pub fn buffer_bytes_by_root(&self) -> std::collections::HashMap<protocol::NodeId, u64> {
        self.renderer.buffer_bytes_by_root()
    }

    /// Render at `width` x `height` from now on. Keeps the device, so it costs only
    /// the new texture and readback buffer.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (texture, view, readback, padded_row) =
            Self::target(&self.device, width, height, self.texture.format());
        (self.texture, self.view, self.readback, self.padded_row) = (texture, view, readback, padded_row);
        (self.width, self.height) = (width, height);
    }

    /// The texture to render into, and the buffer its rows are read back through.
    fn target(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> (wgpu::Texture, wgpu::TextureView, wgpu::Buffer, u32) {
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("offscreen"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // Rows in a buffer copy must be padded to 256 bytes.
        let padded_row =
            (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = gpu_work::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("readback"),
                size: (padded_row * height) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            },
        );
        (texture, view, readback, padded_row)
    }

    /// Wrap a dma-buf, such as a KMS scanout buffer, as a texture to render into. The
    /// buffer is linear (no tiling), `stride` bytes per row, in this target's format.
    /// The texture view keeps the buffer imported for as long as it lives. `read`: it can
    /// be copied from too.
    #[cfg(target_os = "linux")]
    pub fn import_dmabuf(
        &self,
        fd: std::os::fd::OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        read: bool,
    ) -> Result<wgpu::TextureView, String> {
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        usage.set(wgpu::TextureUsages::COPY_SRC, read);
        let texture = self.import_dmabuf_texture(fd, width, height, stride, 0, usage)?;
        Ok(texture.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    /// [`Offscreen::import_dmabuf`] with more say: the image starts `offset` bytes
    /// into the buffer, so a `width` x `height` texture can alias a rectangle of a
    /// bigger buffer (rows still `stride` bytes apart), and `usage` may add
    /// `COPY_DST` or `COPY_SRC` to `RENDER_ATTACHMENT`. Whether the driver takes an offset that
    /// isn't the buffer's start is up to it: kms-probe's bench finds out.
    #[cfg(target_os = "linux")]
    pub fn import_dmabuf_texture(
        &self,
        fd: std::os::fd::OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        offset: u64,
        usage: wgpu::TextureUsages,
    ) -> Result<wgpu::Texture, String> {
        use wgpu::hal;
        if !self.dmabuf_import {
            return Err("this GPU's driver can't import dma-bufs (VK_EXT_external_memory_dma_buf)".into());
        }
        /// DRM_FORMAT_MOD_LINEAR: rows one after another, as dumb buffers are.
        const LINEAR: u64 = 0;
        let format = self.texture.format();
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let hal_desc = hal::TextureDescriptor {
            label: Some("scanout"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: hal_uses(usage),
            memory_flags: hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
        };
        // SAFETY: the device was opened with VULKAN_EXTERNAL_MEMORY_DMA_BUF (checked
        // above), and the fd is a single-plane linear buffer of `stride` bytes per row,
        // big enough for `width` x `height` pixels of `format` from `offset` on.
        let hal_texture = unsafe {
            let device = self.device.as_hal::<hal::api::Vulkan>().ok_or("not a Vulkan device")?;
            device.texture_from_dmabuf_fd(fd, &hal_desc, LINEAR, u64::from(stride), offset)
        }
        .map_err(|e| format!("import dma-buf as a {width}x{height} {format:?} texture: {e}"))?;
        let desc = wgpu::TextureDescriptor {
            label: Some("scanout"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        };
        // SAFETY: `hal_texture` came from this device and matches `desc`; its
        // contents are undefined, which UNINITIALIZED states.
        Ok(unsafe {
            self.device.create_texture_from_hal::<hal::api::Vulkan>(
                hal_texture,
                &desc,
                wgpu::TextureUses::UNINITIALIZED,
            )
        })
    }

    /// The GPU device and queue, for tools (kms-probe's bench) that record their own
    /// passes alongside the renderer's.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Render one frame into the offscreen texture and wait for the GPU, with no
    /// readback: what drawing alone costs, as on the direct scanout path. `damage`: see
    /// [`Offscreen::render`].
    pub fn draw(
        &mut self,
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> Result<FrameStats, String> {
        let view = self.view.clone();
        self.render_to(&view, (self.width, self.height), list, scale, clear, damage)
    }

    /// Render one frame straight into `view` (an imported scanout buffer of `size`)
    /// and wait until the GPU has finished, so the buffer can be shown. No readback.
    /// `damage`: see [`Renderer::render`]; the buffer must hold the frame it was
    /// worked out against.
    pub fn render_to(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> Result<FrameStats, String> {
        let (started, before) = (Instant::now(), gpu_work::so_far());
        let (stats, encoder) = self.encode_to(view, size, list, scale, clear, damage);
        self.stage_fence();
        let index = gpu_work::submit(&self.queue, Some(encoder));
        let (encoded, work) = (Instant::now(), gpu_work::so_far().since(before));
        let fence = self.wait_unless_skipped(index)?;
        self.timing = FrameTiming {
            encode: encoded - started,
            work,
            gpu: encoded.elapsed(),
            fence,
            read: Duration::ZERO,
        };
        Ok(stats)
    }

    /// Draw `list` whole into `view` (`size`), cleared to `clear`: something drawn
    /// beside the frame (a window for an overlay plane). It isn't a frame: the window
    /// buffers aren't used or let go of, nor are cached images and text, which the next
    /// frame keeps or drops as it would anyway.
    ///
    /// Waits for the GPU, unless `fence` allows leaving a fence instead and frames
    /// aren't waited for either ([`Offscreen::skip_gpu_wait`]). Returns whether it left
    /// one: the GPU may be drawing into `view` until the fence that
    /// [`Offscreen::take_aside_fence`] gives is signalled.
    pub fn render_aside(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        fence: bool,
    ) -> Result<bool, String> {
        #[cfg(target_os = "linux")]
        if self.aside_staged {
            // Nobody took the last one's, and its semaphore can't be signalled twice.
            drop(self.take_aside_fence()?);
        }
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.renderer.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            view,
            size,
            scale,
            list,
            clear,
            None,
            false,
        );
        #[cfg(target_os = "linux")]
        if let Some(f) = self.aside_fence.as_ref().filter(|_| fence && self.skip_gpu_wait) {
            // Right before the last submission: see `stage_fence`.
            f.stage(&self.queue);
            gpu_work::submit(&self.queue, Some(encoder));
            self.aside_staged = true;
            return Ok(true);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = fence;
        let index = gpu_work::submit(&self.queue, Some(encoder));
        gpu_work::gpu_wait(|| self.wait(index))?;
        Ok(false)
    }

    /// The fence of what [`Offscreen::render_aside`] last drew and left one for, or
    /// `None` if the GPU has finished it. Getting it waits until the driver has handed
    /// the work to the kernel, so for a sleeping GPU to wake: best done once there's
    /// nothing else to do, after submitting the frame it's shown with. If there's no
    /// fence to be had, this waits for the GPU, and so does all drawn aside after it.
    #[cfg(target_os = "linux")]
    pub fn take_aside_fence(&mut self) -> Result<Option<std::os::fd::OwnedFd>, String> {
        if !std::mem::take(&mut self.aside_staged) {
            return Ok(None);
        }
        let Some(f) = &self.aside_fence else { return Ok(None) };
        match f.export(&self.queue) {
            Ok(fence) => {
                self.poll();
                Ok(fence)
            }
            Err(e) => {
                log::warn!("gpu: {e}; windows drawn for their plane are waited for from now on");
                self.wait_all()?;
                self.aside_fence = None;
                Ok(None)
            }
        }
    }

    /// [`Offscreen::render_aside`] drawing only `region` (logical rects; `None`,
    /// all of it), the rest of `view` kept: what changed of a canvas's picture for
    /// its plane ([`crate::canvas_plane`]).
    pub fn render_aside_in(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        region: Option<&[Rect]>,
    ) -> Result<FrameStats, String> {
        let (started, before) = (Instant::now(), gpu_work::so_far());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            view,
            size,
            scale,
            list,
            clear,
            region,
            false,
        );
        let (encoded, work) = (Instant::now(), gpu_work::so_far().since(before));
        let index = gpu_work::submit(&self.queue, Some(encoder));
        gpu_work::gpu_wait(|| self.wait(index))?;
        self.aside_timing =
            FrameTiming { encode: encoded - started, work, gpu: encoded.elapsed(), ..FrameTiming::default() };
        Ok(stats)
    }

    /// [`Offscreen::render_aside_in`] through `aliases` of parts of the target
    /// ([`crate::alias`]), each drawn whole.
    pub fn render_aside_aliased(
        &mut self,
        aliases: &[crate::render::Alias<'_>],
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
    ) -> Result<FrameStats, String> {
        let (started, before) = (Instant::now(), gpu_work::so_far());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.draw_to(
            &self.device,
            &self.queue,
            &mut encoder,
            crate::render::Target::Aliases(aliases),
            size,
            scale,
            list,
            clear,
            None,
            false,
        );
        let (encoded, work) = (Instant::now(), gpu_work::so_far().since(before));
        let index = gpu_work::submit(&self.queue, Some(encoder));
        gpu_work::gpu_wait(|| self.wait(index))?;
        self.aside_timing =
            FrameTiming { encode: encoded - started, work, gpu: encoded.elapsed(), ..FrameTiming::default() };
        Ok(stats)
    }

    /// [`Offscreen::render_aside`] without waiting for the GPU: the flag returned
    /// turns true once it has drawn it, as seen the next time the device is polled
    /// ([`Offscreen::poll`], or any wait). Something drawn at its own rate (the
    /// background on its plane) so doesn't hold up input or the frame meanwhile.
    pub fn submit_aside(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
    ) -> (FrameStats, std::sync::Arc<std::sync::atomic::AtomicBool>) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.draw(
            &self.device,
            &self.queue,
            &mut encoder,
            view,
            size,
            scale,
            list,
            clear,
            None,
            false,
        );
        gpu_work::submit(&self.queue, Some(encoder));
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = done.clone();
        self.queue.on_submitted_work_done(move || flag.store(true, std::sync::atomic::Ordering::Release));
        // Flushed to the GPU now, not at the next poll.
        let _ = self.device.poll(wgpu::PollType::Poll);
        (stats, done)
    }

    /// Keep what `layers` draw through frames that leave them out
    /// ([`crate::render::Renderer::hold`]).
    pub fn hold(&mut self, layers: Vec<crate::scene::Layer>) {
        self.renderer.hold(layers);
    }

    /// Let wgpu see what the GPU has finished, without waiting.
    pub fn poll(&self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    /// Wait until the GPU has finished everything submitted.
    pub fn wait_all(&self) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .map(|_| ())
            .map_err(|e| format!("poll: {e}"))
    }

    /// The first half of [`Offscreen::render_to`]: record the frame and submit it,
    /// without waiting for the GPU. Pass the index to [`Offscreen::wait`] before the
    /// buffer is shown. Sets no [`Offscreen::timing`].
    /// Draw a partial frame of a `size` target through `aliases`, render targets
    /// that each hold one rectangle of it ([`crate::alias`]), and wait for the GPU.
    /// Each alias is drawn whole.
    pub fn render_aliased(
        &mut self,
        aliases: &[crate::render::Alias<'_>],
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
    ) -> Result<FrameStats, String> {
        let (started, before) = (Instant::now(), gpu_work::so_far());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.render_aliased(
            &self.device,
            &self.queue,
            &mut encoder,
            aliases,
            size,
            scale,
            list,
            clear,
        );
        self.stage_fence();
        let index = gpu_work::submit(&self.queue, Some(encoder));
        let (encoded, work) = (Instant::now(), gpu_work::so_far().since(before));
        let fence = self.wait_unless_skipped(index)?;
        self.timing = FrameTiming {
            encode: encoded - started,
            work,
            gpu: encoded.elapsed(),
            fence,
            read: Duration::ZERO,
        };
        Ok(stats)
    }

    /// Whether a frame can leave a fence rather than be waited for: the driver
    /// exports them ([`crate::frame_fence`]).
    pub fn fences_frames(&self) -> bool {
        #[cfg(target_os = "linux")]
        return self.fence.is_some();
        #[cfg(not(target_os = "linux"))]
        false
    }

    /// The fence of the frame just drawn with [`Offscreen::skip_gpu_wait`]: the GPU
    /// may be drawing it until that's signalled. `None` if it's drawn.
    #[cfg(target_os = "linux")]
    pub fn take_fence(&mut self) -> Option<std::os::fd::OwnedFd> {
        self.frame_fence.take()
    }

    /// Tests: as with a driver that can't export fences.
    #[cfg(all(test, target_os = "linux"))]
    pub fn stop_fencing(&mut self) {
        self.fence = None;
        self.aside_fence = None;
    }

    /// Have the submission about to be made signal the frame's fence, if it won't be
    /// waited for. Only right before the frame's last one: the renderer makes some of
    /// its own while it encodes (window buffers, groups), and the first would take it.
    fn stage_fence(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.frame_fence = None;
            if let Some(f) = self.fence.as_ref().filter(|_| self.skip_gpu_wait) {
                f.stage(&self.queue);
            }
        }
    }

    /// [`Offscreen::wait`], or with [`Offscreen::skip_gpu_wait`] take the frame's
    /// fence and let wgpu tidy up what earlier frames finished with. Without a fence
    /// the frame is waited for, and all after one that couldn't be exported. Returns
    /// how long getting the fence took.
    fn wait_unless_skipped(&mut self, index: wgpu::SubmissionIndex) -> Result<Duration, String> {
        #[cfg(target_os = "linux")]
        if let Some(f) = self.fence.as_ref().filter(|_| self.skip_gpu_wait) {
            let started = Instant::now();
            match f.export(&self.queue) {
                Ok(fence) => {
                    let took = started.elapsed();
                    self.frame_fence = fence;
                    self.poll();
                    return Ok(took);
                }
                Err(e) => {
                    log::warn!("gpu: {e}; frames wait for the GPU from now on");
                    self.wait(index)?;
                    self.fence = None;
                    return Ok(Duration::ZERO);
                }
            }
        }
        self.wait(index).map(|()| Duration::ZERO)
    }

    pub fn submit_to(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> (FrameStats, wgpu::SubmissionIndex) {
        let (stats, encoder) = self.encode_to(view, size, list, scale, clear, damage);
        (stats, gpu_work::submit(&self.queue, Some(encoder)))
    }

    fn encode_to(
        &mut self,
        view: &wgpu::TextureView,
        size: (u32, u32),
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        damage: Option<&[Rect]>,
    ) -> (FrameStats, wgpu::CommandEncoder) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.render(
            &self.device,
            &self.queue,
            &mut encoder,
            view,
            size,
            scale,
            list,
            clear,
            damage,
        );
        (stats, encoder)
    }

    /// Upload the pictures in `held` a strip at a time, in order, at most `budget`
    /// bytes this call ([`Renderer::upload_ahead`]), and forget part-uploaded
    /// pictures no longer held. Returns the blobs now uploaded whole, to be shown.
    pub fn upload_ahead(
        &mut self,
        held: &[(String, std::sync::Arc<crate::image::Image>)],
        budget: usize,
    ) -> Vec<String> {
        self.renderer.keep_partial(|blob| held.iter().any(|(b, _)| b == blob));
        let mut left = budget;
        let mut done = Vec::new();
        for (blob, img) in held {
            if left == 0 {
                break;
            }
            if self.renderer.upload_ahead(&self.device, &self.queue, blob, img, &mut left, budget) {
                done.push(blob.clone());
            }
        }
        if left < budget {
            // Each strip goes to the GPU now, not all together with the next frame.
            gpu_work::submit(&self.queue, None);
        }
        done
    }

    /// Wait until the GPU has finished the submission `index` and all before it.
    pub fn wait(&self, index: wgpu::SubmissionIndex) -> Result<(), String> {
        self.device
            .poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None })
            .map(|_| ())
            .map_err(|e| format!("poll: {e}"))
    }

    /// Render one frame and hand each row of tightly packed pixels to `row`, top to bottom.
    /// `damage`: see [`Renderer::render`]; the offscreen texture holds the last frame
    /// rendered here, so damage worked out against that frame applies.
    pub fn render(
        &mut self,
        list: &DrawList,
        scale: f32,
        clear: Rgba,
        damage: Option<&[Rect]>,
        mut row: impl FnMut(&[u8]),
    ) -> Result<FrameStats, String> {
        let (w, h) = (self.width, self.height);
        let (started, before) = (Instant::now(), gpu_work::so_far());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let stats = self.renderer.render(
            &self.device,
            &self.queue,
            &mut encoder,
            &self.view,
            (w, h),
            scale,
            list,
            clear,
            damage,
        );
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let (encoded, work) = (Instant::now(), gpu_work::so_far().since(before));
        gpu_work::submit(&self.queue, Some(encoder));

        let slice = self.readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .map_err(|e| format!("poll: {e}"))?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| format!("map: {e}"))?;
        let drawn = Instant::now();
        {
            let data = slice.get_mapped_range().map_err(|e| format!("map range: {e:?}"))?;
            for r in data.chunks(self.padded_row as usize) {
                row(&r[..(w * 4) as usize]);
            }
        }
        self.readback.unmap();
        self.timing = FrameTiming {
            encode: encoded - started,
            work,
            gpu: drawn - encoded,
            fence: Duration::ZERO,
            read: drawn.elapsed(),
        };
        Ok(stats)
    }
}

/// The HAL usage a dma-buf texture is created with, for the wgpu usage it's wrapped in.
#[cfg(target_os = "linux")]
fn hal_uses(usage: wgpu::TextureUsages) -> wgpu::TextureUses {
    let mut uses = wgpu::TextureUses::empty();
    if usage.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
        uses |= wgpu::TextureUses::COLOR_TARGET;
    }
    if usage.contains(wgpu::TextureUsages::COPY_DST) {
        uses |= wgpu::TextureUses::COPY_DST;
    }
    if usage.contains(wgpu::TextureUsages::COPY_SRC) {
        uses |= wgpu::TextureUses::COPY_SRC;
    }
    uses
}

/// The wgpu backends to try: `WGPU_BACKEND` if set, otherwise Vulkan, Metal and DX12.
/// OpenGL is left out: the renderer doesn't need it, starting it prints EGL warnings
/// where there is no GL driver (plain QEMU), and where virgl's GL driver exists (UTM)
/// tearing it down aborted the process at exit.
fn backends(from_env: Option<wgpu::Backends>) -> wgpu::Backends {
    from_env.unwrap_or(wgpu::Backends::PRIMARY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;
    use protocol::{NodeKind, SceneOp};
    use serde_json::json;

    #[test]
    fn opengl_is_off_unless_asked_for() {
        let default = backends(None);
        assert!(default.contains(wgpu::Backends::VULKAN | wgpu::Backends::METAL));
        assert!(!default.contains(wgpu::Backends::GL));
        // WGPU_BACKEND still wins, GL included.
        assert_eq!(backends(Some(wgpu::Backends::GL)), wgpu::Backends::GL);
    }

    /// Renders a real frame on whatever GPU (or software adapter) is present.
    /// Skips quietly where no adapter exists, such as a bare CI runner.
    #[test]
    fn renders_a_rounded_rect() {
        let mut scene = Scene::new();
        let props = json!({"x": 10, "y": 10, "w": 80, "h": 40, "radius": 8, "color": "#ff0000"});
        scene.apply_all([
            SceneOp::Create { id: 1, kind: NodeKind::Rect, props: props.as_object().unwrap().clone() },
            SceneOp::Insert { parent: 0, child: 1, index: 0 },
        ]);
        let Some(img) = render_or_skip(&scene.draw_list()) else { return };
        assert_eq!(img.pixel(50, 30), [255, 0, 0, 255], "center is the fill");
        assert_eq!(img.pixel(2, 2), [0, 0, 0, 255], "outside is the clear color");
        assert_eq!(img.pixel(10, 10)[0], 0, "the rounded corner leaves the corner pixel clear");
    }

    /// Region damage must be invisible: redrawing only what changed, over the last
    /// frame, gives exactly the pixels of drawing the new frame from scratch.
    #[test]
    fn a_partial_redraw_matches_a_full_one() {
        use crate::damage::DamageTracker;
        let (w, h) = (1200u32, 800u32);
        let screen = (w as f32, h as f32);
        let mut scene = Scene::new();
        scene.apply_all(crate::demo::build(screen.0, screen.1, 4));
        let mut target = match Offscreen::new(w, h, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => return eprintln!("skipping: {e}"),
            Err(e) => panic!("{e}"),
        };
        let mut tracker = DamageTracker::new(1);
        let first = scene.draw_list();
        assert_eq!(tracker.next_frame(&first, screen), None);
        target.render(&first, 1.0, Rgba::BLACK, None, |_| {}).unwrap();
        tracker.drew(0);

        // Move the frontmost window (just under the top bar) and change the readout.
        let top = scene.top_level();
        let props = json!({"x": 600, "y": 400}).as_object().unwrap().clone();
        scene.apply(SceneOp::Set { id: top[top.len() - 2], props });
        scene.apply(crate::demo::hud("partial redraw"));
        let second = scene.draw_list();
        let damage = tracker.next_frame(&second, screen).expect("a partial redraw");
        assert!(!damage.is_empty());
        let region = tracker.region_for(0, screen).expect("a partial redraw");
        let area: f32 = region.iter().map(Rect::area).sum();
        assert!(area < 0.6 * screen.0 * screen.1, "the damage is part of the screen: {region:?}");
        let mut partial = Vec::new();
        target.render(&second, 1.0, Rgba::BLACK, Some(&region), |r| partial.extend_from_slice(r)).unwrap();

        let full = render(&second, w, h, 1.0).unwrap();
        let differ: Vec<usize> = (0..partial.len() / 4)
            .filter(|&i| partial[i * 4..i * 4 + 4] != full.pixels[i * 4..i * 4 + 4])
            .collect();
        assert!(
            differ.is_empty(),
            "{} pixels differ, first at ({}, {}); damage {region:?}",
            differ.len(),
            differ[0] % w as usize,
            differ[0] / w as usize
        );
    }

    fn render_or_skip(list: &DrawList) -> Option<Image> {
        match render(list, 100, 60, 1.0) {
            Ok(img) => Some(img),
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn crops_to_a_rectangle_kept_within_the_image() {
        // Each pixel's red is its x and green its y.
        let (width, height) = (6, 4);
        let pixels =
            (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 0, 255])).collect();
        let img = Image { width, height, pixels };
        let part = img.crop(Rect { x: 2.0, y: 1.0, w: 3.0, h: 2.0 });
        assert_eq!((part.width, part.height), (3, 2));
        assert_eq!(part.pixel(0, 0), [2, 1, 0, 255]);
        assert_eq!(part.pixel(2, 1), [4, 2, 0, 255]);
        let edge = img.crop(Rect { x: -3.0, y: 2.0, w: 100.0, h: 100.0 });
        assert_eq!((edge.width, edge.height), (6, 2), "kept within the image");
        assert_eq!(edge.pixel(5, 1), [5, 3, 0, 255]);
    }

    #[test]
    fn renders_an_image() {
        // A one-pixel green image stretched over a square.
        let pixels =
            std::sync::Arc::new(crate::image::Image { width: 1, height: 1, rgba: vec![0, 255, 0, 255] });
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            shared: None,
            node: 1,
            blob: "ab".repeat(32),
            pixels: Some(pixels),
            rect: crate::scene::Rect { x: 20.0, y: 10.0, w: 40.0, h: 40.0 },
            clip: crate::scene::Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: None,
            group: None,
        });
        let list = DrawList { layers: vec![layer], ..DrawList::default() };
        let Some(img) = render_or_skip(&list) else { return };
        assert_eq!(img.pixel(40, 30), [0, 255, 0, 255], "the image");
        assert_eq!(img.pixel(80, 30), [0, 0, 0, 255], "beside it, the clear color");
    }

    #[test]
    fn a_picture_in_a_windows_corner_loses_only_the_corner() {
        use crate::scene::Rect;
        // Each of its pixels another colour, drawn one to one, turned or not.
        let (w, h) = (60u32, 40u32);
        let rgba = (0..w * h).flat_map(|i| [(i % w * 4) as u8, (i / w * 6) as u8, 200, 255]).collect();
        let pixels = std::sync::Arc::new(crate::image::Image { width: w, height: h, rgba });
        for turn in [0, 2] {
            let item = crate::scene::ImageItem {
                shared: None,
                node: 1,
                blob: "ef".repeat(32),
                pixels: Some(pixels.clone()),
                rect: Rect { x: 20.0, y: 10.0, w: 60.0, h: 40.0 },
                clip: Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
                radius: 0.0,
                uv: Rect::UNIT,
                turn,
                shader: None,
                group: None,
            };
            // To the bottom right corner of a window that starts left of and above it.
            let window = Rect { x: -100.0, y: -100.0, w: 181.0, h: 151.0 };
            let mut cut = item.clone();
            crate::draw::Inside::of(window, 17.0).unwrap().round_image(&mut cut);
            assert_eq!(cut.radius, 16.0);
            let draw = |i| {
                let layer = crate::scene::Layer { images: vec![i], ..Default::default() };
                render_or_skip(&DrawList { layers: vec![layer], ..DrawList::default() })
            };
            let (Some(whole), Some(cut)) = (draw(item), draw(cut)) else { return };
            assert_eq!(cut.pixel(79, 49), [0, 0, 0, 255], "the corner is gone");
            for (x, y) in (0..100).flat_map(|x| (0..60).map(move |y| (x, y))) {
                if x < 64 || y < 34 {
                    let (a, b) = (whole.pixel(x, y), cut.pixel(x, y));
                    assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 2), "{x},{y}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_picture_uploaded_ahead_goes_up_in_strips_and_is_drawn_from_them() {
        // 8x8: green rows on top, blue below. 32 bytes a row; 80 bytes a call is
        // two rows (the rest of the budget a row doesn't fit), so four calls.
        let (w, h) = (8u32, 8u32);
        let rgba: Vec<u8> = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |_| if y < h / 2 { [0, 255, 0, 255] } else { [0, 0, 255, 255] })
            })
            .collect();
        let ahead = std::sync::Arc::new(crate::image::Image { width: w, height: h, rgba });
        let blob = "cd".repeat(32);
        let mut t = match Offscreen::new(100, 60, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => return eprintln!("skipping: {e}"),
            Err(e) => panic!("{e}"),
        };
        let held = vec![(blob.clone(), ahead)];
        let calls: Vec<usize> = (0..4).map(|_| t.upload_ahead(&held, 80).len()).collect();
        assert_eq!(calls, [0, 0, 0, 1], "done on the fourth call");
        assert_eq!(t.renderer.partial_bytes(), 0, "nothing left part uploaded");
        assert!(t.gpu_memory().images > 0, "the picture, now its own");
        // Drawn with other pixels of that size: the ones uploaded ahead show, so
        // the item didn't upload its own.
        let red = std::sync::Arc::new(crate::image::Image {
            width: w,
            height: h,
            rgba: [255, 0, 0, 255].repeat((w * h) as usize),
        });
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            shared: None,
            node: 1,
            blob,
            pixels: Some(red),
            rect: crate::scene::Rect { x: 20.0, y: 10.0, w: 40.0, h: 40.0 },
            clip: crate::scene::Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: None,
            group: None,
        });
        let list = DrawList { layers: vec![layer], ..DrawList::default() };
        let mut rows = Vec::new();
        t.render(&list, 1.0, Rgba::BLACK, None, |r| rows.extend_from_slice(r)).unwrap();
        let px = |x: usize, y: usize| rows[(y * 100 + x) * 4..][..4].to_vec();
        assert_eq!(px(40, 15), [0, 255, 0, 255], "the top strips");
        assert_eq!(px(40, 45), [0, 0, 255, 255], "the bottom strips");
    }

    #[test]
    fn a_picture_dropped_while_uploading_is_let_go() {
        let mut t = match Offscreen::new(16, 16, wgpu::TextureFormat::Rgba8UnormSrgb) {
            Ok(t) => t,
            Err(e) if e.starts_with("no GPU adapter") => return eprintln!("skipping: {e}"),
            Err(e) => panic!("{e}"),
        };
        let img = std::sync::Arc::new(crate::image::Image { width: 4, height: 4, rgba: vec![9; 64] });
        assert!(t.upload_ahead(&[("ef".repeat(32), img)], 16).is_empty());
        assert_eq!(t.renderer.partial_bytes(), 64);
        assert_eq!(t.gpu_memory().images, 64, "part uploaded counts");
        t.upload_ahead(&[], 16);
        assert_eq!(t.renderer.partial_bytes(), 0);
    }

    #[test]
    fn renders_an_image_turned() {
        // Red on the left, green on the right, drawn into a tall box: turned a
        // quarter right its left side is on top; a quarter left, at the bottom;
        // half way round, on the right.
        let pixels = std::sync::Arc::new(crate::image::Image {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
        });
        let drawn = |turn: u8, w: f32, h: f32| {
            let mut layer = crate::scene::Layer::default();
            layer.images.push(crate::scene::ImageItem {
                shared: None,
                node: 1,
                blob: "ab".repeat(32),
                pixels: Some(pixels.clone()),
                rect: crate::scene::Rect { x: 10.0, y: 5.0, w, h },
                clip: crate::scene::Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 },
                radius: 0.0,
                uv: crate::scene::Rect::UNIT,
                turn,
                shader: None,
                group: None,
            });
            render_or_skip(&DrawList { layers: vec![layer], ..DrawList::default() })
        };
        let (red, green) = ([255, 0, 0, 255], [0, 255, 0, 255]);
        let Some(right) = drawn(1, 20.0, 40.0) else { return };
        assert_eq!((right.pixel(20, 8), right.pixel(20, 42)), (red, green), "a quarter right");
        let Some(left) = drawn(3, 20.0, 40.0) else { return };
        assert_eq!((left.pixel(20, 8), left.pixel(20, 42)), (green, red), "a quarter left");
        let Some(round) = drawn(2, 40.0, 20.0) else { return };
        assert_eq!((round.pixel(13, 15), round.pixel(47, 15)), (green, red), "half way round");
        let Some(upright) = drawn(0, 40.0, 20.0) else { return };
        assert_eq!((upright.pixel(13, 15), upright.pixel(47, 15)), (red, green), "upright");
    }
}
