//! `--gpu`: one decoded frame through the compositor's own video path (#227): its
//! dma-buf imported into the GPU's Vulkan driver as luma (R8) and chroma (RG8)
//! textures, converted to RGBA on the GPU, and read back to compare with ffmpeg.
//! The conversion is timed too, as the desktop runs it once for every frame.

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use compositor::headless::Offscreen;
use compositor::render::ImportedVideo;
use compositor::surface::{SharedBuffer, SharedFormat};
use compositor::yuv::{Nv12Converter, TARGET_FORMAT};
use protocol::surface::Colour;

use crate::{ms, pct};

/// Conversions timed after the first.
const RUNS: usize = 30;

/// Frame `fd`, `width` x `height` shown of rows `pitch` bytes apart, its chroma
/// `chroma_offset` bytes in: imported, converted, and written to `path` as raw RGBA.
pub fn check(
    fd: &OwnedFd,
    (width, height): (u32, u32),
    pitch: u32,
    chroma_offset: u32,
    path: &str,
) -> Result<Vec<String>, String> {
    let gpu = Offscreen::new(16, 16, TARGET_FORMAT)?;
    let (device, queue) = (gpu.device(), gpu.queue());
    let buffer = SharedBuffer {
        id: 1,
        set: 1,
        fd: fd.try_clone().map_err(|e| format!("the frame's descriptor: {e}"))?,
        width,
        height,
        stride: pitch,
        offset: 0,
        // What x264 marks its streams with unless told otherwise; the probe doesn't
        // read the stream's VUI.
        format: SharedFormat::Nv12 { chroma_offset, colour: Colour::default(), tiled: false, ten: false },
    };
    let wait = || device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
    let t = Instant::now();
    let video = ImportedVideo::import(device, &buffer)?;
    let import = t.elapsed();
    let mut converter = Nv12Converter::new(device);
    let target = Nv12Converter::target(device, width, height);
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let t = Instant::now();
    video.convert(device, queue, &mut converter, &view);
    wait().map_err(|e| format!("wait for the GPU: {e}"))?;
    let first = t.elapsed();
    let mut runs: Vec<Duration> = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let t = Instant::now();
        video.convert(device, queue, &mut converter, &view);
        wait().map_err(|e| format!("wait for the GPU: {e}"))?;
        runs.push(t.elapsed());
    }
    let rgba = read(device, queue, &target)?;
    std::fs::write(path, &rgba).map_err(|e| format!("{path}: {e}"))?;
    Ok(vec![
        format!(
            "- GPU: frame 30 imported as R8 + RG8 planes in {:.1} ms; converted in {:.1} ms the first time, \
             then p50 {:.1} ms, p99 {:.1} ({RUNS} runs, each waited for)",
            ms(import),
            ms(first),
            pct(&runs, 0.5),
            pct(&runs, 0.99)
        ),
        format!("- GPU: wrote {width}x{height} RGBA to {path}"),
    ])
}

/// `texture`'s pixels, rows packed.
pub fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
    let (w, h) = (texture.width(), texture.height());
    let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        texture.size(),
    );
    queue.submit(Some(enc.finish()));
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::Wait { submission_index: None, timeout: None })
        .map_err(|e| format!("wait for the readback: {e}"))?;
    let data = buffer.slice(..).get_mapped_range().map_err(|e| format!("map the readback: {e:?}"))?;
    Ok(data.chunks(row as usize).flat_map(|r| r[..(w * 4) as usize].to_vec()).collect())
}
