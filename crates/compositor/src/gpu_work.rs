//! What the drawing thread asked of the GPU's driver, and how long each kind of call
//! held it up: for the KMS backend's slow-frame line ([`crate::stats::SlowFrame`]).
//!
//! On the Pi a frame that takes 70 ms to encode spends it in the driver, not in our
//! code: making a texture can stall for 30 to 65 ms, and a submit may block. Those
//! calls are spread over the renderer, the window buffers, groups, curves and video,
//! so they go through the functions here, which add them up for the thread. A frame's
//! share is the difference between two looks at the sum ([`GpuWork::since`]).
//!
//! The waits between them are counted too, since preparing a plane is mostly those.
//!
//! It costs a few clock reads for each call, and nothing is allocated. glyphon's own
//! uploads aren't counted: they're part of preparing glyphs
//! ([`crate::render::FrameStats::glyphs`]).

use std::cell::Cell;
use std::fmt;
use std::time::{Duration, Instant};

/// One kind of call: how many, how many bytes they were for, and how long they took.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Calls {
    pub count: u32,
    pub bytes: u64,
    pub time: Duration,
}

impl Calls {
    fn add(&mut self, bytes: u64, time: Duration) {
        self.count += 1;
        self.bytes += bytes;
        self.time += time;
    }

    fn since(self, before: Calls) -> Calls {
        Calls {
            count: self.count - before.count,
            bytes: self.bytes - before.bytes,
            time: self.time - before.time,
        }
    }
}

/// The calls one thread has made.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct GpuWork {
    pub textures: Calls,
    pub buffers: Calls,
    /// Shaders and pipelines compiled (no bytes): most are at the start, a few when
    /// something first needs them.
    pub shaders: Calls,
    /// Writes to textures and buffers.
    pub uploads: Calls,
    /// Finishing encoders: recorded passes become the driver's commands (no bytes).
    pub finishes: Calls,
    /// Submissions (no bytes), which also hand over the uploads before them.
    pub submits: Calls,
    /// Buffers made for the display's planes: allocated by the kernel, then imported
    /// (no bytes).
    pub plane_buffers: Calls,
    /// Waits for the last flip to reach the screen, before drawing into a buffer it
    /// may be taking off (no bytes).
    pub flip_waits: Calls,
    /// Waits for the GPU to finish something drawn aside, such as a window for its
    /// plane (no bytes). The frame's own wait is [`crate::headless::FrameTiming::gpu`].
    pub gpu_waits: Calls,
}

thread_local! {
    static WORK: Cell<GpuWork> = const { Cell::new(GpuWork {
        textures: NONE,
        buffers: NONE,
        shaders: NONE,
        uploads: NONE,
        finishes: NONE,
        submits: NONE,
        plane_buffers: NONE,
        flip_waits: NONE,
        gpu_waits: NONE,
    }) };
}

const NONE: Calls = Calls { count: 0, bytes: 0, time: Duration::ZERO };

/// All this thread has done so far.
pub fn so_far() -> GpuWork {
    WORK.get()
}

impl GpuWork {
    /// What was done after `before`, an earlier look on the same thread.
    pub fn since(self, before: GpuWork) -> GpuWork {
        GpuWork {
            textures: self.textures.since(before.textures),
            buffers: self.buffers.since(before.buffers),
            shaders: self.shaders.since(before.shaders),
            uploads: self.uploads.since(before.uploads),
            finishes: self.finishes.since(before.finishes),
            submits: self.submits.since(before.submits),
            plane_buffers: self.plane_buffers.since(before.plane_buffers),
            flip_waits: self.flip_waits.since(before.flip_waits),
            gpu_waits: self.gpu_waits.since(before.gpu_waits),
        }
    }

    /// How long all of it took. None of it overlaps.
    pub fn time(&self) -> Duration {
        self.kinds().iter().map(|(_, c)| c.time).sum()
    }

    fn kinds(&self) -> [(&'static str, Calls); 9] {
        [
            ("textures", self.textures),
            ("buffers", self.buffers),
            ("shaders", self.shaders),
            ("uploads", self.uploads),
            ("finish", self.finishes),
            ("submit", self.submits),
            ("plane buffer", self.plane_buffers),
            ("flip wait", self.flip_waits),
            ("GPU wait", self.gpu_waits),
        ]
    }
}

/// Each kind there was any of, with its count, size and milliseconds:
/// `textures ×2 8.3 MB 31.0, submit ×3 40.2`. Nothing for none.
impl fmt::Display for GpuWork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut comma = "";
        for (name, c) in self.kinds().into_iter().filter(|(_, c)| c.count > 0) {
            write!(f, "{comma}{name} ×{}", c.count)?;
            if c.bytes > 0 {
                write!(f, " {:.2} MB", c.bytes as f64 / 1e6)?;
            }
            write!(f, " {:.1}", c.time.as_secs_f64() * 1000.0)?;
            comma = ", ";
        }
        Ok(())
    }
}

/// Run `call`, and count it as one of `kind`.
fn count<T>(kind: impl FnOnce(&mut GpuWork) -> &mut Calls, bytes: u64, call: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let out = call();
    let mut work = WORK.get();
    kind(&mut work).add(bytes, started.elapsed());
    WORK.set(work);
    out
}

/// The bytes of a texture's pixels, without what the driver adds.
fn texture_bytes(desc: &wgpu::TextureDescriptor<'_>) -> u64 {
    let texels = u64::from(desc.size.width) * u64::from(desc.size.height);
    let (w, h) = desc.format.block_dimensions();
    let block = u64::from(desc.format.block_copy_size(None).unwrap_or(4));
    texels / u64::from(w * h) * u64::from(desc.size.depth_or_array_layers) * block
}

/// [`wgpu::Device::create_texture`], counted.
pub fn texture(device: &wgpu::Device, desc: &wgpu::TextureDescriptor<'_>) -> wgpu::Texture {
    count(|w| &mut w.textures, texture_bytes(desc), || device.create_texture(desc))
}

/// [`wgpu::Device::create_buffer`], counted.
pub fn buffer(device: &wgpu::Device, desc: &wgpu::BufferDescriptor<'_>) -> wgpu::Buffer {
    count(|w| &mut w.buffers, desc.size, || device.create_buffer(desc))
}

/// [`wgpu::Device::create_shader_module`], counted.
pub fn shader(device: &wgpu::Device, desc: wgpu::ShaderModuleDescriptor<'_>) -> wgpu::ShaderModule {
    count(|w| &mut w.shaders, 0, || device.create_shader_module(desc))
}

/// [`wgpu::Device::create_render_pipeline`], counted.
pub fn pipeline(device: &wgpu::Device, desc: &wgpu::RenderPipelineDescriptor<'_>) -> wgpu::RenderPipeline {
    count(|w| &mut w.shaders, 0, || device.create_render_pipeline(desc))
}

/// [`wgpu::Queue::write_texture`], counted.
pub fn write_texture(
    queue: &wgpu::Queue,
    to: wgpu::TexelCopyTextureInfo<'_>,
    data: &[u8],
    layout: wgpu::TexelCopyBufferLayout,
    size: wgpu::Extent3d,
) {
    count(|w| &mut w.uploads, data.len() as u64, || queue.write_texture(to, data, layout, size));
}

/// [`wgpu::Queue::write_buffer`], counted.
pub fn write_buffer(queue: &wgpu::Queue, to: &wgpu::Buffer, offset: u64, data: &[u8]) {
    count(|w| &mut w.uploads, data.len() as u64, || queue.write_buffer(to, offset, data));
}

/// Finish `encoder` and submit it, counting each; with none, submit the uploads
/// waiting.
pub fn submit(queue: &wgpu::Queue, encoder: Option<wgpu::CommandEncoder>) -> wgpu::SubmissionIndex {
    let commands = encoder.map(|e| count(|w| &mut w.finishes, 0, || e.finish()));
    count(|w| &mut w.submits, 0, || queue.submit(commands))
}

/// Make a buffer for a plane with `make`, counted.
pub fn plane_buffer<T>(make: impl FnOnce() -> T) -> T {
    count(|w| &mut w.plane_buffers, 0, make)
}

/// Wait for a flip with `wait`, counted.
pub fn flip_wait<T>(wait: impl FnOnce() -> T) -> T {
    count(|w| &mut w.flip_waits, 0, wait)
}

/// Wait for the GPU with `wait`, counted.
pub fn gpu_wait<T>(wait: impl FnOnce() -> T) -> T {
    count(|w| &mut w.gpu_waits, 0, wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frames_share_is_the_difference_of_two_looks() {
        let before = so_far();
        count(|w| &mut w.uploads, 1_500_000, || std::thread::sleep(Duration::from_millis(2)));
        count(|w| &mut w.uploads, 500_000, || ());
        count(|w| &mut w.submits, 0, || ());
        let work = so_far().since(before);
        assert_eq!((work.uploads.count, work.uploads.bytes, work.submits.count), (2, 2_000_000, 1));
        assert!(work.uploads.time >= Duration::from_millis(2));
        assert_eq!(work.time(), work.uploads.time + work.submits.time);
        assert_eq!(so_far().since(so_far()), GpuWork::default());
    }

    #[test]
    fn another_threads_calls_are_its_own() {
        let before = so_far();
        std::thread::spawn(|| count(|w| &mut w.submits, 0, || ())).join().unwrap();
        assert_eq!(so_far().since(before), GpuWork::default());
    }

    #[test]
    fn says_only_what_there_was() {
        let ms = Duration::from_millis;
        let work = GpuWork {
            textures: Calls { count: 2, bytes: 8_300_000, time: ms(31) },
            submits: Calls { count: 3, bytes: 0, time: ms(40) },
            ..GpuWork::default()
        };
        assert_eq!(work.to_string(), "textures ×2 8.30 MB 31.0, submit ×3 40.0");
        assert_eq!(GpuWork::default().to_string(), "");
        let waits = GpuWork {
            flip_waits: Calls { count: 1, bytes: 0, time: ms(12) },
            gpu_waits: Calls { count: 1, bytes: 0, time: ms(9) },
            ..GpuWork::default()
        };
        assert_eq!(waits.to_string(), "flip wait ×1 12.0, GPU wait ×1 9.0");
    }

    /// The frame's timing holds what the renderer did for it.
    #[test]
    fn a_frame_drawn_counts_its_calls() {
        use crate::scene::{DrawList, Rgba};
        let Ok(mut gpu) = crate::headless::Offscreen::new(64, 64, wgpu::TextureFormat::Bgra8UnormSrgb) else {
            return eprintln!("no GPU adapter: skipped");
        };
        gpu.draw(&DrawList::default(), 1.0, Rgba([10, 20, 30, 255]), None).expect("draws");
        let t = gpu.timing;
        assert!(t.work.finishes.count >= 1 && t.work.submits.count >= 1, "{t:?}");
        assert!(t.work.time() <= t.encode, "{t:?}");
    }
}
