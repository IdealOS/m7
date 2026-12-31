//! Video frames (NV12) to RGBA on the GPU, once per frame as it arrives.
//!
//! A decoder writes NV12: a luma plane, then a half-size plane of Cb and Cr. The
//! renderer samples the two planes as an R8 and an RG8 texture (a surface's dma-buf
//! imported twice, at two offsets) and runs one pass into an RGBA texture of the
//! frame's size. From there the frame is an image like any surface's: clipped,
//! rounded, layered, damage-tracked and scaled by the image pipeline, so nothing
//! downstream knows it was video.
//!
//! Converting here, not in the Pi's ISP, keeps the frames NV12 end to end: no RGBA
//! copy in CMA, which runs out first (docs/spikes.md, Spike L), and the same frames
//! can go to an overlay plane as they are.
//!
//! 10-bit video from Intel's decoders is the same with 16-bit samples (P010), in R16 and
//! RG16 textures.
//!
//! The Pi 4's H.265 decoder writes columns 128 bytes wide instead ([`Columns`]), which
//! its Vulkan driver has no format for. [`ColumnConverter`] samples each column as
//! textures of its own and draws it as a strip of the picture.

use crate::gpu_work;
use std::collections::HashMap;

use protocol::surface::{Colour, Matrix};

use crate::surface::Columns;

/// The texture format a converted frame is in: the one images use, so a frame
/// looks the same either way.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The affine map from sampled (Y, Cb, Cr, 1), each 0..1 as an 8-bit texture gives
/// them, to gamma-encoded (R', G', B'), as a column-major 4x4 matrix: columns for
/// luma, Cb, Cr and the constant.
pub fn matrix(colour: Colour) -> [[f32; 4]; 4] {
    // R' = Y + a*Cr, G' = Y - b*Cb - c*Cr, B' = Y + d*Cb, with Y in 0..1 and Cb, Cr
    // in -0.5..0.5 (ITU-R BT.709 and BT.601).
    let (a, b, c, d) = match colour.matrix {
        Matrix::Bt709 => (1.5748, 0.1873, 0.4681, 1.8556),
        Matrix::Bt601 => (1.402, 0.344_136, 0.714_136, 1.772),
    };
    // Limited range: luma from 16 to 235, chroma 16 to 240 around 128 (of 255).
    let (ys, yo, cs) =
        if colour.full_range { (1.0, 0.0, 1.0) } else { (255.0 / 219.0, 16.0 / 255.0, 255.0 / 224.0) };
    let co = 128.0 / 255.0;
    let y = [ys, ys, ys, 0.0];
    let cb = [0.0, -b * cs, d * cs, 0.0];
    let cr = [a * cs, -c * cs, 0.0, 0.0];
    let k = [-(ys * yo) - cr[0] * co, -(ys * yo) - (cb[1] + cr[1]) * co, -(ys * yo) - cb[2] * co, 1.0];
    [y, cb, cr, k]
}

/// The conversion pass: its pipeline, and a uniform buffer per colour setting seen.
pub struct Nv12Converter {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: HashMap<(Matrix, bool, bool), wgpu::Buffer>,
}

impl Nv12Converter {
    pub fn new(device: &wgpu::Device) -> Nv12Converter {
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("nv12"),
                source: wgpu::ShaderSource::Wgsl(include_str!("nv12.wgsl").into()),
            },
        );
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nv12"),
            entries: &[
                texture(0),
                texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nv12"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = gpu_work::pipeline(
            device,
            &wgpu::RenderPipelineDescriptor {
                label: Some("nv12"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: TARGET_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            },
        );
        // Chroma is half size: filtering spreads it over the luma pixels between.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nv12"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Nv12Converter { pipeline, layout, sampler, params: HashMap::new() }
    }

    /// A texture to convert frames of `width` by `height` into, and to draw from.
    pub fn target(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
        gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("video frame"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: TARGET_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
        )
    }

    /// Convert the frame in `luma` (R8) and `chroma` (RG8, half size) into `target`, or if
    /// `ten`, in R16 and RG16 with 10-bit samples at the top,
    /// submitted now: later submissions (the frame that draws it) see the result.
    /// A new bind group every time: v3dv copies a linear texture into a tiled one
    /// when a bind group sampling it is first bound, and keeps showing that copy.
    pub fn convert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        luma: &wgpu::TextureView,
        chroma: &wgpu::TextureView,
        (colour, ten): (Colour, bool),
        target: &wgpu::TextureView,
    ) {
        let params = self.params.entry((colour.matrix, colour.full_range, ten)).or_insert_with(|| {
            let mut m = matrix(colour);
            if ten {
                // The top byte is the 8-bit code the matrix is for: 0xff00 is its 1.0.
                m[..3].iter_mut().flatten().for_each(|v| *v *= 65535.0 / 65280.0);
            }
            let bytes: Vec<u8> = m.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            let buffer = gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some("nv12 params"),
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            );
            gpu_work::write_buffer(queue, &buffer, 0, &bytes);
            buffer
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(luma) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(chroma) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 3, resource: params.as_entire_binding() },
            ],
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("nv12") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("nv12"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    // Every pixel is written, so nothing need be loaded.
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
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu_work::submit(queue, Some(encoder));
    }
}

/// A column of a video frame ([`Columns`]), as textures: rows of luma, and of chroma at
/// half size each way.
pub struct Column {
    pub luma: wgpu::TextureView,
    pub chroma: wgpu::TextureView,
}

/// The conversion pass for frames in columns: a strip of the target for each.
pub struct ColumnConverter {
    layout: wgpu::BindGroupLayout,
    eight: wgpu::RenderPipeline,
    ten: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    /// The latest frame's uniforms, and what they were made from.
    params: Option<(Columns, (u32, u32), wgpu::Buffer)>,
}

impl ColumnConverter {
    pub fn new(device: &wgpu::Device) -> ColumnConverter {
        let shader = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("columns"),
                source: wgpu::ShaderSource::Wgsl(include_str!("columns.wgsl").into()),
            },
        );
        let entry =
            |binding, visibility, ty| wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let texture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let uniform = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("columns"),
            entries: &[
                entry(0, wgpu::ShaderStages::FRAGMENT, texture),
                entry(1, wgpu::ShaderStages::FRAGMENT, texture),
                entry(2, wgpu::ShaderStages::FRAGMENT, sampler),
                entry(3, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("columns"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |fragment| {
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some("columns"),
                    layout: Some(&pipeline_layout),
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
                        entry_point: Some(fragment),
                        compilation_options: Default::default(),
                        targets: &[Some(TARGET_FORMAT.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("columns"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        ColumnConverter {
            eight: pipeline("fs_eight"),
            ten: pipeline("fs_ten"),
            layout,
            sampler,
            params: None,
        }
    }

    /// The size to convert a `size` picture into. The Pi's GPU takes about 4 ms for each
    /// 1280x720 of 8-bit video and 11 ms of 10-bit (docs/spikes.md), so more than it can
    /// draw in time is made smaller, and scaled up again when it's shown.
    pub fn target_size(size: (u32, u32), ten: bool) -> (u32, u32) {
        let most = if ten { 1280.0 * 720.0 } else { 1920.0 * 1080.0 };
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let k = (most / (w * h)).sqrt().min(1.0);
        ((w * k).round().max(1.0) as u32, (h * k).round().max(1.0) as u32)
    }

    /// Convert the frame in `columns`, laid out as `format` and `size` pixels, into
    /// `target`, submitted now. New bind groups every time, as [`Nv12Converter::convert`]
    /// says.
    pub fn convert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        columns: &[Column],
        format: &Columns,
        size: (u32, u32),
        target: &wgpu::TextureView,
    ) {
        if !self.params.as_ref().is_some_and(|(f, s, _)| (f, *s) == (format, size)) {
            let across = format.across() as f32;
            let column = [across / size.0 as f32, across, size.1 as f32, 0.0];
            let m = matrix(format.colour);
            let bytes: Vec<u8> = m.iter().flatten().chain(&column).flat_map(|v| v.to_le_bytes()).collect();
            let buffer = gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some("columns params"),
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            );
            gpu_work::write_buffer(queue, &buffer, 0, &bytes);
            self.params = Some((*format, size, buffer));
        }
        let Some((_, _, params)) = &self.params else { return };
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("columns") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("columns"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(if format.ten { &self.ten } else { &self.eight });
            for (n, column) in (0..).zip(columns) {
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("columns"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&column.luma),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&column.chroma),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry { binding: 3, resource: params.as_entire_binding() },
                    ],
                });
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..4, n..n + 1);
            }
        }
        gpu_work::submit(queue, Some(encoder));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::Offscreen;
    #[cfg(target_os = "linux")]
    use crate::render::{Planes, shared_planes};
    #[cfg(target_os = "linux")]
    use crate::surface::SharedBuffer;

    /// R'G'B' (0..255) from 8-bit Y, Cb, Cr through [`matrix`], as the shader does.
    fn rgb(colour: Colour, y: u8, cb: u8, cr: u8) -> [f32; 3] {
        let m = matrix(colour);
        let v = [y as f32 / 255.0, cb as f32 / 255.0, cr as f32 / 255.0, 1.0];
        std::array::from_fn(|i| (0..4).map(|c| m[c][i] * v[c]).sum::<f32>().clamp(0.0, 1.0) * 255.0)
    }

    fn close(got: [f32; 3], want: [f32; 3]) -> bool {
        got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 2.0)
    }

    const LIMITED_709: Colour = Colour { matrix: Matrix::Bt709, full_range: false };
    const LIMITED_601: Colour = Colour { matrix: Matrix::Bt601, full_range: false };
    const FULL_709: Colour = Colour { matrix: Matrix::Bt709, full_range: true };

    #[test]
    fn the_matrix_maps_reference_colours() {
        // Limited range: 16 is black, 235 white, chroma 128 grey.
        assert!(close(rgb(LIMITED_709, 16, 128, 128), [0.0; 3]));
        assert!(close(rgb(LIMITED_709, 235, 128, 128), [255.0; 3]));
        assert!(close(rgb(LIMITED_601, 126, 128, 128), [128.0; 3]));
        // Full range: 0 and 255.
        assert!(close(rgb(FULL_709, 0, 128, 128), [0.0; 3]));
        assert!(close(rgb(FULL_709, 255, 128, 128), [255.0; 3]));
        // Pure red, as each standard codes it.
        assert!(
            close(rgb(LIMITED_709, 63, 102, 240), [255.0, 0.0, 0.0]),
            "{:?}",
            rgb(LIMITED_709, 63, 102, 240)
        );
        assert!(
            close(rgb(LIMITED_601, 81, 90, 240), [255.0, 0.0, 0.0]),
            "{:?}",
            rgb(LIMITED_601, 81, 90, 240)
        );
        // Pure blue in BT.709 limited range.
        assert!(
            close(rgb(LIMITED_709, 32, 240, 118), [0.0, 0.0, 255.0]),
            "{:?}",
            rgb(LIMITED_709, 32, 240, 118)
        );
        // The two matrices disagree on the same values, which is why it's said.
        assert!(!close(rgb(LIMITED_601, 63, 102, 240), [255.0, 0.0, 0.0]));
    }

    /// A 2x2-pixel-block test frame: four colours in quadrants, as NV12 planes.
    fn quadrants(w: u32, h: u32, colours: [(u8, u8, u8); 4]) -> (Vec<u8>, Vec<u8>) {
        let pick = |x: u32, y: u32| colours[((y >= h / 2) as usize) * 2 + (x >= w / 2) as usize];
        let luma = (0..h).flat_map(|y| (0..w).map(move |x| pick(x, y).0)).collect();
        let chroma = (0..h / 2)
            .flat_map(|y| (0..w / 2).flat_map(move |x| [pick(x * 2, y * 2).1, pick(x * 2, y * 2).2]))
            .collect();
        (luma, chroma)
    }

    fn plane(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        w: u32,
        h: u32,
        bytes: &[u8],
    ) -> wgpu::TextureView {
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test plane"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bpp = format.block_copy_size(None).unwrap();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) },
            size,
        );
        texture.create_view(&Default::default())
    }

    /// The target's pixels, read back: RGBA bytes, rows packed.
    fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        data.chunks(row as usize).flat_map(|r| r[..(w * 4) as usize].to_vec()).collect()
    }

    #[test]
    fn the_gpu_converts_a_frame_as_the_matrix_says() {
        let Ok(gpu) = Offscreen::new(4, 4, TARGET_FORMAT) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let (device, queue) = (gpu.device(), gpu.queue());
        let (w, h) = (16, 8);
        // White, red and blue in BT.709 limited range, and black.
        let colours = [(235, 128, 128), (63, 102, 240), (32, 240, 118), (16, 128, 128)];
        let (y, c) = quadrants(w, h, colours);
        let luma = plane(device, queue, wgpu::TextureFormat::R8Unorm, w, h, &y);
        let chroma = plane(device, queue, wgpu::TextureFormat::Rg8Unorm, w / 2, h / 2, &c);
        let target = Nv12Converter::target(device, w, h);
        let mut conv = Nv12Converter::new(device);
        conv.convert(
            device,
            queue,
            &luma,
            &chroma,
            (LIMITED_709, false),
            &target.create_view(&Default::default()),
        );
        let px = read(device, queue, &target, w, h);
        // The middle of each quadrant, away from where filtering blends them.
        let at = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [px[i] as f32, px[i + 1] as f32, px[i + 2] as f32]
        };
        for ((x, y), want) in [
            ((2, 1), [255.0; 3]),
            ((13, 1), [255.0, 0.0, 0.0]),
            ((2, 6), [0.0, 0.0, 255.0]),
            ((13, 6), [0.0; 3]),
        ] {
            assert!(close(at(x, y), want), "({x}, {y}): {:?}, wanted {want:?}", at(x, y));
        }
        // Read as BT.601, the same red is visibly off.
        conv.convert(
            device,
            queue,
            &luma,
            &chroma,
            (LIMITED_601, false),
            &target.create_view(&Default::default()),
        );
        let px601 = read(device, queue, &target, w, h);
        let i = ((w + 13) * 4) as usize;
        // BT.601 gives that red less of itself (~233 against 255).
        assert!(
            (px[i] as i32 - px601[i] as i32) > 10,
            "601 {} and 709 {} should differ on red",
            px601[i],
            px[i]
        );
        // The same frame in 10 bits.
        if !device.features().contains(wgpu::Features::TEXTURE_FORMAT_16BIT_NORM) {
            return eprintln!("no 16-bit textures: 10-bit skipped");
        }
        let wide =
            |v: &[u8]| -> Vec<u8> { v.iter().flat_map(|&b| (u16::from(b) << 8).to_le_bytes()).collect() };
        let luma = plane(device, queue, wgpu::TextureFormat::R16Unorm, w, h, &wide(&y));
        let chroma = plane(device, queue, wgpu::TextureFormat::Rg16Unorm, w / 2, h / 2, &wide(&c));
        conv.convert(
            device,
            queue,
            &luma,
            &chroma,
            (LIMITED_709, true),
            &target.create_view(&Default::default()),
        );
        let ten = read(device, queue, &target, w, h);
        assert!(ten.iter().zip(&px).all(|(a, b)| a.abs_diff(*b) <= 1), "{ten:?}, and in 8 bits {px:?}");
        // And its two more bits count: half a step of an 8-bit code of grey.
        let grey = |code: u16| (0..w * h).flat_map(|_| (code << 6).to_le_bytes()).collect::<Vec<u8>>();
        let middle = vec![0x80; (w * h / 2) as usize].iter().flat_map(|&b| [0, b]).collect::<Vec<u8>>();
        let chroma = plane(device, queue, wgpu::TextureFormat::Rg16Unorm, w / 2, h / 2, &middle);
        let shades = [400, 402, 404, 406].map(|code| {
            let luma = plane(device, queue, wgpu::TextureFormat::R16Unorm, w, h, &grey(code));
            let view = target.create_view(&Default::default());
            conv.convert(device, queue, &luma, &chroma, (LIMITED_709, true), &view);
            read(device, queue, &target, w, h)[0]
        });
        assert!(shades[3] >= shades[0] + 2 && shades.is_sorted(), "{shades:?}");
    }

    /// A dma-buf holding `bytes`, if this machine lets us make one (`/dev/udmabuf`).
    #[cfg(target_os = "linux")]
    fn dma_buf(bytes: &[u8]) -> Option<std::os::fd::OwnedFd> {
        use std::io::Write;
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        #[repr(C)]
        struct Create {
            memfd: u32,
            flags: u32,
            offset: u64,
            size: u64,
        }
        const UDMABUF_CREATE: u64 = 0x4018_7542;
        let dev = std::fs::OpenOptions::new().read(true).write(true).open("/dev/udmabuf").ok()?;
        let size = bytes.len().next_multiple_of(4096) as u64;
        // SAFETY: a valid name; the descriptor it returns is ours alone.
        let mut memory = unsafe {
            let fd = libc::memfd_create(c"frame".as_ptr(), libc::MFD_ALLOW_SEALING);
            assert!(fd >= 0);
            std::fs::File::from_raw_fd(fd)
        };
        memory.set_len(size).unwrap();
        memory.write_all(bytes).unwrap();
        let create = Create { memfd: memory.as_raw_fd() as u32, flags: 1, offset: 0, size };
        // SAFETY: the seal it needs, then its one argument, which outlives the call.
        unsafe {
            assert_eq!(libc::fcntl(memory.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_SHRINK), 0);
            let fd = libc::ioctl(dev.as_raw_fd(), UDMABUF_CREATE as _, &create);
            assert!(fd >= 0, "udmabuf: {}", std::io::Error::last_os_error());
            Some(OwnedFd::from_raw_fd(fd))
        }
    }

    #[test]
    fn a_frame_too_big_to_draw_in_time_is_made_smaller() {
        assert_eq!(ColumnConverter::target_size((1920, 1080), false), (1920, 1080));
        assert_eq!(ColumnConverter::target_size((3840, 2160), false), (1920, 1080));
        assert_eq!(ColumnConverter::target_size((1920, 1080), true), (1280, 720));
        assert_eq!(ColumnConverter::target_size((640, 360), true), (640, 360));
    }

    #[test]
    fn the_gpu_converts_a_frame_in_columns() {
        let Ok(gpu) = Offscreen::new(4, 4, TARGET_FORMAT) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let (device, queue) = (gpu.device(), gpu.queue());
        // Two whole columns and a part of one, in quadrants of white, red, blue and black.
        let colours = [(235, 128, 128), (63, 102, 240), (32, 240, 118), (16, 128, 128)];
        let (w, h) = (300, 16);
        let pick = |x: u32, y: u32| colours[((y >= h / 2) as usize) * 2 + (x >= w / 2) as usize];
        for ten in [false, true] {
            let format = Columns { ten, rows: 24, chroma_offset: 16 * 128, colour: LIMITED_709 };
            let across = format.across();
            // The same frame as a decoder leaves it in memory.
            let mut frame: Vec<u8> = Vec::new();
            let columns: Vec<Column> = (0..format.count(w))
                .map(|n| {
                    let row = |sample: &dyn Fn(u32) -> u8| -> Vec<u8> {
                        if !ten {
                            return (0..across).map(sample).collect();
                        }
                        let word =
                            |i: u32| (0..3).fold(0, |v, k| v | u32::from(sample(i * 3 + k)) << 2 << (10 * k));
                        (0..across / 3).flat_map(|i| word(i).to_le_bytes()).collect()
                    };
                    let x = n * across;
                    let luma: Vec<u8> = (0..h).flat_map(|y| row(&|i| pick(x + i, y).0)).collect();
                    let chroma: Vec<u8> = (0..h / 2)
                        .flat_map(|y| {
                            row(&|i| {
                                let c = pick(x + (i & !1), y * 2);
                                if i & 1 == 0 { c.1 } else { c.2 }
                            })
                        })
                        .collect();
                    frame.extend(luma.iter().chain(&chroma));
                    use wgpu::TextureFormat as F;
                    if ten {
                        Column {
                            luma: plane(device, queue, F::Rgb10a2Unorm, 32, h, &luma),
                            chroma: plane(device, queue, F::Rgb10a2Unorm, 32, h / 2, &chroma),
                        }
                    } else {
                        Column {
                            luma: plane(device, queue, F::R8Unorm, 128, h, &luma),
                            chroma: plane(device, queue, F::Rg8Unorm, 64, h / 2, &chroma),
                        }
                    }
                })
                .collect();
            let target = Nv12Converter::target(device, w, h);
            let view = target.create_view(&Default::default());
            ColumnConverter::new(device).convert(device, queue, &columns, &format, (w, h), &view);
            let px = read(device, queue, &target, w, h);
            #[cfg(target_os = "linux")]
            if device.features().contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
                && let Some(fd) = dma_buf(&frame)
            {
                let format = crate::surface::SharedFormat::Columns(format);
                let buffer =
                    SharedBuffer { id: 1, set: 1, fd, width: w, height: h, stride: 128, offset: 0, format };
                let Ok(Planes::Columns(planes, c)) = shared_planes(device, &buffer) else {
                    panic!("ten {ten}: {:?}", shared_planes(device, &buffer).err());
                };
                let target = Nv12Converter::target(device, w, h);
                let view = target.create_view(&Default::default());
                ColumnConverter::new(device).convert(device, queue, &planes, &c, (w, h), &view);
                assert!(read(device, queue, &target, w, h) == px, "ten {ten}: in place it looks different");
                eprintln!("ten {ten}: checked in a dma-buf too");
            }
            // Every pixel but those the filtering blends, either side of the middle.
            for y in (0..h).filter(|y| !(h / 2 - 2..h / 2 + 2).contains(y)) {
                for x in (0..w).filter(|x| !(w / 2 - 3..w / 2 + 3).contains(x)) {
                    let i = ((y * w + x) * 4) as usize;
                    let got = [0, 1, 2].map(|k| f32::from(px[i + k]));
                    let (y8, cb, cr) = pick(x, y);
                    let want = rgb(LIMITED_709, y8, cb, cr);
                    assert!(close(got, want), "ten {ten} ({x}, {y}): {got:?}, wanted {want:?}");
                }
            }
        }
    }
}
