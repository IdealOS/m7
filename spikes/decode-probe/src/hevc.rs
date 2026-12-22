//! `--hevc-formats`: whether the display and the GPU take the frames the Pi 4's HEVC
//! decoder writes (#487), before there's a parser to decode anything with.
//!
//! `rpi-hevc-dec` writes only column-tiled frames: columns 128 bytes wide, each its
//! luma rows then its chroma rows (`NC12`, and `NC30` with three 10-bit samples to a
//! 32-bit word). This asks the decoder for its own buffers in each format, paints
//! colour bars into them, puts them on an overlay plane, reads the screen back to
//! check the colours, flips between them at the display's rate watching for underruns,
//! and times drawing one on the GPU, each column imported as a texture of its own
//! (the Vulkan driver knows no column format).

use std::num::NonZeroU32;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use compositor::backend::kms::display::{Card, Display};
use compositor::headless::Offscreen;
use drm::buffer::Handle as GemHandle;
use drm::control::{Device as _, framebuffer, plane};
use v4l2::{BUF_TYPE_VIDEO_CAPTURE as CAPTURE, Device, MEMORY_MMAP, PixFormat, fourcc};

use crate::run::cma;
use crate::{Options, fit, ms, pct};

const CARD: &str = "rpi-hevc-dec";
/// `V4L2_PIX_FMT_NV12_COL128` and `V4L2_PIX_FMT_NV12_10_COL128`.
const NC12: u32 = fourcc(b"NC12");
const NC30: u32 = fourcc(b"NC30");
/// A column's width in bytes.
const COLUMN: u32 = 128;
/// As many frames as a player would have: a full set of references and some to show.
const BUFFERS: u32 = 8;

/// 100% bars in limited range BT.709 (Y, Cb, Cr), and what they are in RGB.
const BARS: [([u16; 3], [u8; 3]); 7] = [
    ([235, 128, 128], [255, 255, 255]),
    ([219, 16, 138], [255, 255, 0]),
    ([188, 154, 16], [0, 255, 255]),
    ([173, 42, 26], [0, 255, 0]),
    ([78, 214, 230], [255, 0, 255]),
    ([63, 102, 240], [255, 0, 0]),
    ([32, 240, 118], [0, 0, 255]),
];

/// One size and depth of frame, as the decoder lays it out.
struct Layout {
    size: (u32, u32),
    ten: bool,
    /// Rows from one column to the next, luma and chroma.
    column_rows: u32,
    /// Luma rows in a column, padding included.
    luma_rows: u32,
    columns: u32,
}

impl Layout {
    /// From the decoder's format: its `bytesperline` is a column's rows.
    fn of(size: (u32, u32), ten: bool, f: &PixFormat) -> Layout {
        let columns = f.sizeimage / (f.bytesperline * COLUMN);
        Layout { size, ten, column_rows: f.bytesperline, luma_rows: f.height, columns }
    }

    /// Samples across a column.
    fn across(&self) -> u32 {
        if self.ten { 96 } else { COLUMN }
    }

    /// Paint the bars, moved right by `shift` pixels so that flips are visible.
    fn paint(&self, out: &mut [u8], shift: u32) {
        let (w, h) = self.size;
        let bar = |x: u32| BARS[(((x + shift) % w) * 7 / w) as usize].0;
        for column in 0..self.columns {
            let mut luma = [0u8; COLUMN as usize];
            let mut chroma = luma;
            let x0 = column * self.across();
            if self.ten {
                // Each 32-bit word is three samples, the first in the low bits.
                let words = |v: &dyn Fn(u32) -> u16, row: &mut [u8]| {
                    for (i, word) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let i = i as u32 * 3;
                        let n = (0..3).fold(0, |n, k| n | u32::from(v(i + k) * 4) << (10 * k));
                        *word = n.to_le_bytes();
                    }
                };
                words(&|i| bar(x0 + i)[0], &mut luma);
                words(&|i| bar(x0 + (i & !1))[1 + (i & 1) as usize], &mut chroma);
            } else {
                for i in 0..COLUMN {
                    luma[i as usize] = bar(x0 + i)[0] as u8;
                    chroma[i as usize] = bar(x0 + (i & !1))[1 + (i & 1) as usize] as u8;
                }
            }
            let start = (column * self.column_rows * COLUMN) as usize;
            for row in 0..h + h / 2 {
                let (at, line) = if row < h { (row, &luma) } else { (self.luma_rows + row - h, &chroma) };
                let at = start + (at * COLUMN) as usize;
                out[at..at + COLUMN as usize].copy_from_slice(line);
            }
        }
    }
}

/// `drm_mode_fb_cmd2`.
#[repr(C)]
#[derive(Default)]
struct FbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifiers: [u64; 4],
}

/// `DRM_IOCTL_MODE_ADDFB2`, `_IOWR('d', 0xb8, struct drm_mode_fb_cmd2)`.
const ADDFB2: u64 = 0xc068_64b8;
/// `DRM_MODE_FB_MODIFIERS`.
const MODIFIERS: u32 = 2;

/// A framebuffer of a frame laid out as `l` in the buffer `handle`. By hand, since the
/// drm crate's list of formats has no P030.
fn framebuffer(card: &Card, l: &Layout, handle: GemHandle) -> Result<framebuffer::Handle, String> {
    // DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT(rows): vendor 7, the column's rows
    // from bit 8, SAND128 (4) below.
    let modifier = 7 << 56 | u64::from(l.column_rows) << 8 | 4;
    let (handle, pitch) = (u32::from(handle), l.columns * COLUMN);
    let mut c = FbCmd2 {
        width: l.size.0,
        height: l.size.1,
        pixel_format: fourcc(if l.ten { b"P030" } else { b"NV12" }),
        flags: MODIFIERS,
        handles: [handle, handle, 0, 0],
        pitches: [pitch, pitch, 0, 0],
        offsets: [0, l.luma_rows * COLUMN, 0, 0],
        modifiers: [modifier, modifier, 0, 0],
        ..Default::default()
    };
    // SAFETY: the ioctl's own structure, on an open DRM device.
    if unsafe { libc::ioctl(card.as_fd().as_raw_fd(), ADDFB2 as _, &mut c) } != 0 {
        return Err(format!("a framebuffer: {}", std::io::Error::last_os_error()));
    }
    Ok(framebuffer::Handle::from(NonZeroU32::new(c.fb_id).ok_or("framebuffer 0")?))
}

/// How often the display ran out of data to show, if the kernel says.
fn underruns() -> Option<u64> {
    std::fs::read_dir("/sys/kernel/debug/dri")
        .ok()?
        .flatten()
        .find_map(|d| std::fs::read_to_string(d.path().join("hvs_underrun")).ok()?.trim().parse().ok())
}

pub fn run(o: &Options) -> Result<Vec<String>, String> {
    let dev = v4l2::find(CARD)?;
    let names = |t| dev.formats(t).iter().map(|(c, _)| v4l2::fourcc_name(*c)).collect::<Vec<_>>().join(", ");
    let mut out = vec![
        format!("**{}: {}**, CMA {}", dev.path, dev.card, cma()),
        format!("- reads {}; writes {}", names(v4l2::BUF_TYPE_VIDEO_OUTPUT), names(CAPTURE)),
    ];
    let mut display = if o.null { None } else { Some(Display::open_mode(o.card.as_deref(), 2, o.mode)?) };
    if let Some(d) = &mut display {
        d.fill_buffer(d.back_index(), 0xff20_2020)?;
        d.flip()?;
    }
    let gpu = Offscreen::new(16, 16, wgpu::TextureFormat::Rgba8UnormSrgb)?;
    for size in [(1920, 1080), (3840, 2160)] {
        for ten in [false, true] {
            out.push(format!("**{}x{} {}-bit**", size.0, size.1, if ten { 10 } else { 8 }));
            if let Err(e) = one(&mut display, &gpu, size, ten, &mut out) {
                out.push(format!("- FAILED: {e}"));
            }
        }
    }
    Ok(out)
}

fn one(
    display: &mut Option<Display>,
    gpu: &Offscreen,
    size: (u32, u32),
    ten: bool,
    out: &mut Vec<String>,
) -> Result<(), String> {
    // A decoder of its own each time: the format can't change once it has buffers.
    let dev: Device = v4l2::find(CARD)?;
    let pixelformat = if ten { NC30 } else { NC12 };
    let f = dev.set_format(
        CAPTURE,
        PixFormat { width: size.0, height: size.1, pixelformat, ..Default::default() },
    )?;
    if f.pixelformat != pixelformat {
        return Err(format!("the decoder offers {} instead", v4l2::fourcc_name(f.pixelformat)));
    }
    let count = dev.request_buffers(CAPTURE, MEMORY_MMAP, BUFFERS)?;
    let l = Layout::of(size, ten, &f);
    out.push(format!(
        "- {count} of {BUFFERS} buffers of {:.1} MB: {} columns of {} rows, chroma after {}; CMA {}",
        f64::from(f.sizeimage) / 1e6,
        l.columns,
        l.column_rows,
        l.luma_rows,
        cma()
    ));
    let mut fds = Vec::new();
    for i in 0..count {
        l.paint(dev.map(CAPTURE, i)?.bytes_mut(), i * 8);
        fds.push(dev.export(CAPTURE, i)?);
    }
    if let Some(d) = display {
        for (what, dest) in places(d.mode_size(), size) {
            match show(d, &l, &fds, dest) {
                Ok(line) => out.push(format!("- plane, {what} ({}x{}): {line}", dest.2, dest.3)),
                Err(e) => out.push(format!("- plane, {what} ({}x{}): FAILED: {e}", dest.2, dest.3)),
            }
        }
    }
    for target in [fit(size, (0, 0, 3440, 1440)), fit(size, (0, 0, 1100, 1100))] {
        out.push(draw(gpu, &l, &fds[0], (target.2, target.3))?);
    }
    Ok(())
}

type Dest = (i32, i32, u32, u32);

/// Full screen, and a window's size.
fn places(mode: (u32, u32), size: (u32, u32)) -> [(&'static str, Dest); 2] {
    [("full screen", fit(size, (0, 0, mode.0, mode.1))), ("in a window", fit(size, (100, 100, 1100, 1100)))]
}

fn show(d: &mut Display, l: &Layout, fds: &[OwnedFd], dest: Dest) -> Result<String, String> {
    let plane = d
        .planes()?
        .iter()
        .find(|p| {
            p.kind == "overlay"
                && p.this_display
                && p.formats.iter().any(|f| f == if l.ten { "P030" } else { "NV12" })
        })
        .ok_or("no overlay plane reads it")?
        .id;
    let plane = plane::Handle::from(NonZeroU32::new(plane).ok_or("plane 0")?);
    let mut fbs = Vec::new();
    let mut shown = || -> Result<String, String> {
        let (card, crtc) = d.card();
        for fd in fds {
            let handle = card.prime_fd_to_buffer(fd.as_fd()).map_err(|e| format!("import: {e}"))?;
            fbs.push(framebuffer(card, l, handle)?);
        }
        let src = (0, 0, l.size.0 << 16, l.size.1 << 16);
        let before = underruns();
        let (mut took, start) = (Vec::new(), Instant::now());
        for i in 0..180 {
            let t = Instant::now();
            card.set_plane(plane, crtc, Some(fbs[i % fbs.len()]), 0, dest, src)
                .map_err(|e| format!("set the plane: {e}"))?;
            took.push(t.elapsed());
        }
        let rate = took.len() as f64 / start.elapsed().as_secs_f64();
        card.set_plane(plane, crtc, Some(fbs[0]), 0, dest, src).map_err(|e| format!("set the plane: {e}"))?;
        let under = match (before, underruns()) {
            (Some(a), Some(b)) => format!("{} underruns", b - a),
            _ => "underruns not reported".into(),
        };
        let seen = d.capture().map_err(|e| format!("read the screen back: {e}"))?;
        let mut off = 0;
        for (i, (_, want)) in BARS.iter().enumerate() {
            let x = dest.0 as u32 + dest.2 * (2 * i as u32 + 1) / 14;
            for part in [1, 4, 7] {
                let y = dest.1 as u32 + dest.3 * part / 8;
                let at = ((y * seen.width + x) * 4) as usize;
                off = (0..3).map(|c| seen.pixels[at + c].abs_diff(want[c])).fold(off, u8::max);
            }
        }
        Ok(format!(
            "{rate:.1} flips a second, p99 {:.1} ms, {under}; bars read back at most {off} of 255 off",
            pct(&took, 0.99)
        ))
    };
    let r = shown();
    let (card, crtc) = d.card();
    let _ = card.set_plane(plane, crtc, None, 0, (0, 0, 0, 0), (0, 0, 0, 0));
    for fb in fbs {
        let _ = card.destroy_framebuffer(fb);
    }
    r
}

/// Import `fd`'s bytes from `offset` as a `width` x `height` texture, a column wide.
fn import(
    device: &wgpu::Device,
    fd: &OwnedFd,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
    offset: u32,
) -> Result<wgpu::TextureView, String> {
    use wgpu::hal;
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let fd = fd.try_clone().map_err(|e| format!("its descriptor: {e}"))?;
    let desc = hal::TextureDescriptor {
        label: Some("column"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUses::RESOURCE,
        memory_flags: hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    // SAFETY: a linear buffer of this device's, big enough for the column at `offset`.
    let texture = unsafe {
        let device = device.as_hal::<hal::api::Vulkan>().ok_or("not a Vulkan device")?;
        device.texture_from_dmabuf_fd(fd, &desc, 0, u64::from(COLUMN), u64::from(offset))
    }
    .map_err(|e| format!("import a column as {format:?}: {e}"))?;
    let desc = wgpu::TextureDescriptor {
        label: Some("column"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    // SAFETY: made on this device, as `desc` says, and already painted.
    let texture = unsafe {
        device.create_texture_from_hal::<hal::api::Vulkan>(texture, &desc, wgpu::TextureUses::UNINITIALIZED)
    };
    Ok(texture.create_view(&Default::default()))
}

/// Draw the frame into a texture of `target`'s size, a strip for each column, timed.
fn draw(gpu: &Offscreen, l: &Layout, fd: &OwnedFd, target: (u32, u32)) -> Result<String, String> {
    use wgpu::TextureFormat as F;
    let (device, queue) = (gpu.device(), gpu.queue());
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("columns"),
        source: wgpu::ShaderSource::Wgsl(include_str!("columns.wgsl").into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("columns"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some(if l.ten { "fs_ten" } else { "fs_eight" }),
            compilation_options: Default::default(),
            targets: &[Some(F::Rgba8UnormSrgb.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let t = Instant::now();
    let mut groups = Vec::new();
    for c in 0..l.columns {
        let start = c * l.column_rows * COLUMN;
        let (luma, chroma) =
            if l.ten { (F::Rgb10a2Unorm, F::Rgb10a2Unorm) } else { (F::R8Unorm, F::Rg8Unorm) };
        let (lw, cw) = if l.ten { (32, 32) } else { (128, 64) };
        let luma = import(device, fd, luma, (lw, l.size.1), start)?;
        let chroma = import(device, fd, chroma, (cw, l.size.1 / 2), start + l.luma_rows * COLUMN)?;
        // Where the column goes: its left and right in 0..1 of the picture, and the
        // picture's size in samples.
        let across = l.across() as f32;
        let place = [c as f32 * across / l.size.0 as f32, (c + 1) as f32 * across / l.size.0 as f32];
        let params: Vec<u8> =
            [place[0], place[1], across, l.size.1 as f32].iter().flat_map(|v| v.to_le_bytes()).collect();
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("column"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, &params);
        let mut entries = vec![
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&luma) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&chroma) },
            wgpu::BindGroupEntry { binding: 3, resource: uniform.as_entire_binding() },
        ];
        if !l.ten {
            entries.push(wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&sampler),
            });
        }
        groups.push(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("column"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        }));
    }
    let imported = t.elapsed();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame"),
        size: wgpu::Extent3d { width: target.0, height: target.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: F::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut runs: Vec<Duration> = Vec::new();
    for _ in 0..31 {
        let t = Instant::now();
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("columns"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            for g in &groups {
                pass.set_bind_group(0, g, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        queue.submit(Some(enc.finish()));
        device
            .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
            .map_err(|e| format!("wait for the GPU: {e}"))?;
        runs.push(t.elapsed());
    }
    let seen = crate::gpu::read(device, queue, &texture)?;
    let mut off = 0;
    for (i, (_, want)) in BARS.iter().enumerate() {
        let x = target.0 * (2 * i as u32 + 1) / 14;
        for part in [1, 4, 7] {
            let at = ((target.1 * part / 8 * target.0 + x) * 4) as usize;
            off = (0..3).map(|c| seen[at + c].abs_diff(want[c])).fold(off, u8::max);
        }
    }
    Ok(format!(
        "- GPU, into {}x{}: {} columns imported in {:.1} ms, drawn in p50 {:.1} ms, p99 {:.1}; bars at most {off} of 255 off",
        target.0,
        target.1,
        l.columns,
        ms(imported),
        pct(&runs[1..], 0.5),
        pct(&runs[1..], 0.99)
    ))
}
