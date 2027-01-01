//! Drawn frames as video encoders take them: NV12 at the video's size, read back into
//! memory. (The Pi's encoder reads the display's own buffers, and needs none of this.)
//!
//! [`Grabber::convert`] goes with drawing a frame, and is a small part of what that costs.
//! What it made stays on the GPU, so [`Grabber::read`] can fetch the last frame whenever
//! the video needs one, long after it was drawn.

use wgpu::util::DeviceExt as _;

const LUMA: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const CHROMA: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

pub struct Grabber {
    size: (u32, u32),
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The luma, then the chroma.
    planes: [(wgpu::Texture, wgpu::RenderPipeline); 2],
}

/// Where a `source` frame goes in a `video`: x, y, width and height in the video's
/// pixels. All of it is shown, as large as fits; but one that's only a pixel too big, as
/// a video's sides are even, loses that pixel and stays sharp.
fn place(source: (u32, u32), video: (u32, u32)) -> [f32; 4] {
    let (sw, sh, vw, vh) = (source.0 as f32, source.1 as f32, video.0 as f32, video.1 as f32);
    if (0.0..=1.0).contains(&(sw - vw)) && (0.0..=1.0).contains(&(sh - vh)) {
        return [0.0, 0.0, sw, sh];
    }
    let scale = (vw / sw).min(vh / sh);
    // A video in the frame's own shape, but for whole blocks: no thin black edges.
    let fill = |len: f32, all: f32| if all - len < 16.0 { all } else { len.round() };
    let (w, h) = (fill(sw * scale, vw), fill(sh * scale, vh));
    [((vw - w) / 2.0).floor(), ((vh - h) / 2.0).floor(), w, h]
}

impl Grabber {
    /// For a video of `size`, whose sides are even.
    pub fn new(device: &wgpu::Device, size: (u32, u32)) -> Grabber {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grab"),
            source: wgpu::ShaderSource::Wgsl(include_str!("grab.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("grab"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("grab"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pipelines = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("grab"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let plane = |format, (width, height), entry_point| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("grab"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("grab"),
                layout: Some(&pipelines),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            (texture, pipeline)
        };
        let planes = [plane(LUMA, size, "fs_luma"), plane(CHROMA, (size.0 / 2, size.1 / 2), "fs_chroma")];
        Grabber { size, layout, sampler, planes }
    }

    /// The bytes from one row to the next in what's read, for both planes. The chroma is
    /// right after the luma's rows.
    pub fn stride(&self) -> u32 {
        self.size.0.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
    }

    /// Memory for [`Grabber::read`].
    pub fn buffer(&self, device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grab"),
            size: u64::from(self.stride()) * u64::from(self.size.1 * 3 / 2),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        })
    }

    /// Convert `part` (x, y, width and height) of the frame drawn in `source`, which can be
    /// sampled.
    pub fn convert(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        part: [u32; 4],
    ) {
        let [px, py, pw, ph] = part;
        let [x, y, w, h] = place((pw, ph), self.size);
        let linear = f32::from(u8::from(source.format().is_srgb()));
        let [px, py, pw, ph] = [px, py, pw, ph].map(|v| v as f32);
        let (across, down) = (source.width() as f32, source.height() as f32);
        let values = [x, y, w, h, px, py, pw, ph, across, down, linear, 0.0];
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grab"),
            contents: &values.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("grab"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&source.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        for (texture, pipeline) in &self.planes {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("grab"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &texture.create_view(&Default::default()),
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Copy the last frame converted into `buffer`, one of [`Grabber::buffer`]'s.
    pub fn read(&self, encoder: &mut wgpu::CommandEncoder, buffer: &wgpu::Buffer) {
        let mut offset = 0;
        for (texture, _) in &self.planes {
            encoder.copy_texture_to_buffer(
                texture.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: Some(self.stride()),
                        rows_per_image: None,
                    },
                },
                texture.size(),
            );
            offset += u64::from(self.stride()) * u64::from(texture.height());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::Offscreen;

    #[test]
    fn a_frame_fills_a_video_of_its_shape_and_is_centred_in_another() {
        assert_eq!(place((1920, 1080), (1920, 1080)), [0.0, 0.0, 1920.0, 1080.0]);
        assert_eq!(place((1367, 769), (1366, 768)), [0.0, 0.0, 1367.0, 769.0], "a pixel lost");
        assert_eq!(place((3440, 1440), (1920, 800)), [0.0, 0.0, 1920.0, 800.0]);
        assert_eq!(place((800, 800), (1600, 800)), [400.0, 0.0, 800.0, 800.0]);
        assert_eq!(place((1000, 500), (1000, 700)), [0.0, 100.0, 1000.0, 500.0]);
    }

    /// `w` by `h` pixels from `colour`, as `format` has them.
    fn frame(
        gpu: &Offscreen,
        format: wgpu::TextureFormat,
        (w, h): (u32, u32),
        colour: impl Fn(u32, u32) -> [u8; 4],
    ) -> wgpu::Texture {
        let bytes: Vec<u8> = (0..w * h).flat_map(|i| colour(i % w, i / w)).collect();
        gpu.device().create_texture_with_data(
            gpu.queue(),
            &wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &bytes,
        )
    }

    /// What a video of `size` gets of `source`: the luma, and the chroma, without padding.
    fn grabbed(gpu: &Offscreen, source: &wgpu::Texture, size: (u32, u32)) -> (Vec<u8>, Vec<u8>) {
        grabbed_part(gpu, source, [0, 0, source.width(), source.height()], size)
    }

    /// The same of `part` of it.
    fn grabbed_part(
        gpu: &Offscreen,
        source: &wgpu::Texture,
        part: [u32; 4],
        size: (u32, u32),
    ) -> (Vec<u8>, Vec<u8>) {
        let (device, queue) = (gpu.device(), gpu.queue());
        let grabber = Grabber::new(device, size);
        let buffer = grabber.buffer(device);
        let mut encoder = device.create_command_encoder(&Default::default());
        grabber.convert(device, &mut encoder, source, part);
        grabber.read(&mut encoder, &buffer);
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).unwrap();
        let data = buffer.slice(..).get_mapped_range().unwrap();
        let mut rows = data.chunks(grabber.stride() as usize).map(|r| &r[..size.0 as usize]);
        let luma = rows.by_ref().take(size.1 as usize).flatten().copied().collect();
        (luma, rows.flatten().copied().collect())
    }

    #[test]
    fn colours_are_as_the_matrix_says_and_edges_stay_sharp() {
        let Ok(gpu) = Offscreen::new(4, 4, wgpu::TextureFormat::Rgba8Unorm) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // White, red, blue and grey, in columns four pixels wide.
        let colours = [[255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255], [128, 128, 128, 255]];
        let expected = [(235, 128, 128), (63, 102, 240), (32, 240, 118), (126, 128, 128)];
        let near = |a: u8, b: i32| (i32::from(a) - b).abs() <= 1;
        for format in [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb] {
            let source = frame(&gpu, format, (16, 8), |x, _| colours[(x / 4) as usize]);
            let (luma, chroma) = grabbed(&gpu, &source, (16, 8));
            for x in 0..16 {
                let (y, u, v) = expected[x / 4];
                assert!(near(luma[x + 32], y), "{format:?}, column {x}: {} for {y}", luma[x + 32]);
                let c = &chroma[x / 2 * 2 + 16..][..2];
                assert!(near(c[0], u) && near(c[1], v), "{format:?}, column {x}: {c:?} for {u} {v}");
            }
        }
    }

    #[test]
    fn a_part_of_a_frame_is_that_part_pixel_for_pixel() {
        let Ok(gpu) = Offscreen::new(4, 4, wgpu::TextureFormat::Rgba8Unorm) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // Each pixel a grey of its own.
        let source = frame(&gpu, wgpu::TextureFormat::Rgba8Unorm, (16, 12), |x, y| {
            let v = (x + y * 16) as u8;
            [v, v, v, 255]
        });
        let (luma, _) = grabbed_part(&gpu, &source, [5, 3, 8, 6], (8, 6));
        for (i, &got) in luma.iter().enumerate() {
            let v = (5 + i % 8 + (3 + i / 8) * 16) as f32;
            let want = 16.0 + 219.0 * v / 255.0;
            assert!((f32::from(got) - want).abs() <= 1.0, "pixel {i}: {got}, not {want}");
        }
        // Twice as large, in the same video.
        let (luma, _) = grabbed_part(&gpu, &source, [0, 0, 16, 12], (8, 6));
        let want = 16.0 + 219.0 * 8.5 / 255.0;
        assert!((f32::from(luma[0]) - want).abs() <= 1.0, "the average of four: {}", luma[0]);
    }

    #[test]
    fn a_frame_twice_the_size_is_averaged_and_whats_beside_one_is_black() {
        let Ok(gpu) = Offscreen::new(4, 4, wgpu::TextureFormat::Rgba8Unorm) else {
            return eprintln!("no GPU adapter: skipped");
        };
        // Lines a pixel wide, black and white: grey at half the size, not one or the other.
        let lines = |x: u32, _| if x.is_multiple_of(2) { [255; 4] } else { [0, 0, 0, 255] };
        let source = frame(&gpu, wgpu::TextureFormat::Rgba8Unorm, (32, 32), lines);
        let (luma, _) = grabbed(&gpu, &source, (16, 16));
        assert!(luma.iter().all(|&y| (125..=126).contains(&y)), "{luma:?}");

        let source = frame(&gpu, wgpu::TextureFormat::Rgba8Unorm, (32, 32), |_, _| [255; 4]);
        let (luma, chroma) = grabbed(&gpu, &source, (96, 32));
        let row = &luma[96 * 9..96 * 10];
        assert!(row[..32].iter().chain(&row[64..]).all(|&y| y == 16), "{row:?}");
        assert!(row[32..64].iter().all(|&y| y == 235), "{row:?}");
        assert!(chroma.iter().all(|&c| c == 128));
    }
}
