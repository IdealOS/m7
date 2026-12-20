//! `effects`: each built-in shader effect on a window-sized node (plan B3 in
//! docs/pi4-gpu-measurements.md), and two other ways to blur, to see what a
//! rewrite of the 64-tap disk would buy.

use std::sync::Arc;
use std::time::Instant;

use compositor::image::Image;
use compositor::shader::{EFFECTS, ShaderRunner, ShaderSpec};
use serde_json::{Value, json};

use super::{Bench, Summary, round3, summarize};

/// Node sizes: a window, and a full HD one.
const SIZES: [(u32, u32); 2] = [(1000, 700), (1920, 1080)];
/// Blur radii, CSS px (the blur effect's default is 6, frosted's 20).
const RADII: [f32; 3] = [6.0, 20.0, 40.0];

/// A photo-sized picture with detail in it: gradients, rings and noise.
fn picture() -> Arc<Image> {
    let (w, h) = (1600u32, 1200u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let mut seed = 0x1234_5678u32;
    for y in 0..h {
        for x in 0..w {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let ring = (((fx - 0.5).hypot(fy - 0.5) * 40.0).sin() * 0.5 + 0.5) * 80.0;
            let noise = (seed & 31) as f32;
            rgba.extend([
                (fx * 160.0 + ring + noise).min(255.0) as u8,
                (fy * 160.0 + noise).min(255.0) as u8,
                (200.0 - ring + noise).clamp(0.0, 255.0) as u8,
                255,
            ]);
        }
    }
    Arc::new(Image { width: w, height: h, rgba })
}

fn spec(code: &'static str, params: Value, picture: &Arc<Image>) -> ShaderSpec {
    ShaderSpec {
        node: 1,
        code,
        params,
        source: "bench picture".into(),
        source_px: Some(picture.clone()),
        backdrop: None,
        backdrop_px: None,
        progress: 0.5,
        seconds: 0.0,
        padding: 0.0,
        mouse: [0.0; 4],
        click: [0.0; 4],
    }
}

/// The variants' shader: a full-screen triangle sampling `t`, and fragment entry
/// points for the 64-tap disk as the prelude does it, the same disk from a table,
/// and dual Kawase's two passes. `TAPS` is filled in by [`variants_source`].
const VARIANTS: &str = "
struct U { r: vec2f, half_texel: vec2f };
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@group(0) @binding(2) var<uniform> u: U;
struct V { @builtin(position) pos: vec4f, @location(0) uv: vec2f };
@vertex fn vs(@builtin(vertex_index) i: u32) -> V {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: V;
  o.pos = vec4f(p[i], 0.0, 1.0);
  o.uv = vec2f(p[i].x * 0.5 + 0.5, 0.5 - p[i].y * 0.5);
  return o;
}
fn premul(c: vec4f) -> vec4f { return vec4f(c.rgb * c.a, c.a); }
fn tap(uv: vec2f) -> vec4f { return premul(textureSampleLevel(t, s, uv, 0.0)); }
// As shader_prelude.wgsl's blurTex was before #370: a golden-angle disk worked out per tap.
@fragment fn disk(in: V) -> @location(0) vec4f {
  var acc = vec4f(0.0);
  var wsum = 0.0;
  for (var i = 0u; i < 64u; i++) {
    let fi = f32(i) + 0.5;
    let rr = sqrt(fi / 64.0);
    let a = fi * 2.39996323;
    let o = vec2f(cos(a), sin(a)) * rr;
    let w = exp(-rr * rr * 2.0);
    acc += tap(in.uv + o * u.r) * w;
    wsum += w;
  }
  return acc / wsum;
}
// The same disk, its offsets and (normalized) weights in a table.
const TAPS = array<vec3f, 64>(__TAPS__);
@fragment fn table(in: V) -> @location(0) vec4f {
  var acc = vec4f(0.0);
  for (var i = 0u; i < 64u; i++) {
    let k = TAPS[i];
    acc += tap(in.uv + k.xy * u.r) * k.z;
  }
  return acc;
}
// Dual Kawase: down to half resolution, then up, each tap offset by the radius.
@fragment fn down(in: V) -> @location(0) vec4f {
  let o = u.half_texel;
  return (tap(in.uv) * 4.0 + tap(in.uv - o) + tap(in.uv + o) + tap(in.uv + vec2f(o.x, -o.y))
    + tap(in.uv - vec2f(o.x, -o.y))) / 8.0;
}
@fragment fn up(in: V) -> @location(0) vec4f {
  let o = u.half_texel;
  var c = tap(in.uv + vec2f(-o.x * 2.0, 0.0)) + tap(in.uv + vec2f(o.x * 2.0, 0.0))
    + tap(in.uv + vec2f(0.0, -o.y * 2.0)) + tap(in.uv + vec2f(0.0, o.y * 2.0));
  c += (tap(in.uv + vec2f(-o.x, o.y)) + tap(in.uv + vec2f(o.x, o.y)) + tap(in.uv + vec2f(o.x, -o.y))
    + tap(in.uv + vec2f(-o.x, -o.y))) * 2.0;
  return c / 12.0;
}
";

/// The golden-angle disk's 64 taps, `(x, y, weight)`, the weights summing to 1:
/// the prelude's fallback table.
pub(super) fn disk_taps() -> Vec<[f32; 3]> {
    compositor::shader::disk_taps()
}

fn variants_source() -> String {
    let taps: Vec<String> =
        disk_taps().iter().map(|[x, y, w]| format!("vec3f({x:.7}, {y:.7}, {w:.9})")).collect();
    VARIANTS.replace("__TAPS__", &taps.join(", "))
}

/// The blur variants' pipelines and the picture they sample.
struct Variants {
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    picture: wgpu::TextureView,
    uniform: wgpu::Buffer,
    disk: wgpu::RenderPipeline,
    table: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
}

/// The format the effects draw in (`ShaderRunner::run`'s).
const EFFECT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl Variants {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, img: &Image) -> Variants {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bench blur variants"),
            source: wgpu::ShaderSource::Wgsl(variants_source().into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bench blur"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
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
            label: Some("bench blur"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry: &str| {
            eprintln!("kms-probe: bench effects: blur variant {entry}");
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: EFFECT_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let (disk, table, down, up) = (pipeline("disk"), pipeline("table"), pipeline("down"), pipeline("up"));
        let size = wgpu::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bench blur picture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: EFFECT_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &img.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(img.width * 4),
                rows_per_image: None,
            },
            size,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bench blur"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Variants {
            layout,
            sampler,
            picture: texture.create_view(&Default::default()),
            uniform,
            disk,
            table,
            down,
            up,
        }
    }

    fn bind(&self, device: &wgpu::Device, source: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bench blur"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(source) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.uniform.as_entire_binding() },
            ],
        })
    }
}

/// One full-target pass of `pipeline` into `view`, sampling through `group`.
fn pass(
    enc: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("bench blur"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

impl Bench<'_> {
    pub(super) fn effects(&mut self) -> Result<(), String> {
        self.heading(
            "effects: the built-in shader effects on a window-sized node",
            "GPU time (p50 / p90) for `ShaderRunner::run` to render each effect in \
             `compositor::shader::EFFECTS` once, with its default parameters, over a \
             1600x1200 picture, into a node of each size: from the call (which records \
             and submits it) until the GPU is done. First: the first frame, which \
             compiles the effect and uploads the picture. With `V3D_DEBUG=shaderdb` set, \
             each effect's compiler lines follow a `kms-probe: bench effects: NAME` line \
             in the log.",
        );
        let picture = picture();
        let mut runner = ShaderRunner::new(self.device());
        let cell = |s: &Summary| format!("{:.2} / {:.2} ms", s.p50, s.p90);
        let (a, b) = (SIZES[0], SIZES[1]);
        self.out.push(format!(
            "| Effect | Parameters | {}x{} | {}x{} | First ({}x{}) |",
            a.0, a.1, b.0, b.1, a.0, a.1
        ));
        self.out.push("| --- | --- | --- | --- | --- |".into());
        // The last of each: the radius a little different every frame, so the blur
        // made ahead of the effect is made again each time (`"moving": true`).
        let mut runs: Vec<(&'static str, &'static str, Value)> =
            EFFECTS.iter().map(|&(name, code)| (name, code, json!({}))).collect();
        for (name, key) in [("blur", "radius"), ("frosted", "blur")] {
            let code = compositor::shader::effect(name).ok_or("no such effect")?;
            for r in RADII {
                runs.push((name, code, json!({ key: r })));
            }
            runs.push((name, code, json!({ key: 20.0, "moving": true })));
        }
        for (name, code, params) in runs {
            let moving = params.get("moving").is_some();
            let radius_key = params.as_object().and_then(|o| o.keys().find(|k| *k != "moving").cloned());
            let mut cells = Vec::new();
            let mut first = 0.0;
            for (i, &(w, h)) in SIZES.iter().enumerate() {
                let mut spec = spec(code, params.clone(), &picture);
                if i == 0 {
                    eprintln!("kms-probe: bench effects: {name} {params}");
                }
                let mut v = Vec::with_capacity(self.frames);
                for f in 0..self.warmup + self.frames {
                    // A new time each frame, so the runner draws it again.
                    spec.seconds = f as f32 / 60.0;
                    if moving && let Some(k) = &radius_key {
                        spec.params[k.as_str()] = json!(20.0 + (f % 2) as f32 * 0.25);
                    }
                    let t0 = Instant::now();
                    if runner.run(self.device(), self.target.queue(), &spec, (w, h), 1.0).is_none() {
                        return Err(format!("effect {name} didn't run"));
                    }
                    self.finish()?;
                    if i == 0 && f == 0 {
                        first = t0.elapsed().as_secs_f64() * 1000.0;
                    }
                    if f >= self.warmup {
                        v.push(t0.elapsed());
                    }
                }
                let s = summarize(&v);
                cells.push(cell(&s));
                let mut j = s.json();
                j["params"] = params.clone();
                j["size"] = json!([w, h]);
                if i == 0 {
                    j["first_ms"] = round3(first).into();
                }
                self.row("effects", name, j);
            }
            let shown = if params.as_object().is_some_and(|o| o.is_empty()) {
                "defaults".into()
            } else {
                params.to_string()
            };
            self.out.push(format!("| {name} | {shown} | {} | {} | {first:.1} ms |", cells[0], cells[1]));
        }
        self.out.push(String::new());
        Ok(())
    }

    /// The blur variants, a section of their own: on the Pi they once hung the GPU
    /// (an MMU fault), which lost every effect timed before them.
    pub(super) fn blur(&mut self) -> Result<(), String> {
        self.heading(
            "blur-variants: three ways to write the blur",
            "Over the effects section's picture, into targets of each size.",
        );
        self.blur_variants(&picture())
    }

    /// Today's disk, the same disk from a table, and dual Kawase, in a harness of
    /// their own, at each radius and size.
    fn blur_variants(&mut self, picture: &Image) -> Result<(), String> {
        self.out.push(
            "Blur variants, written in the bench (not in `effects/`), over the same picture: \
             **disk:** the prelude's 64-tap golden-angle disk, offsets and weights worked out \
             per tap (sqrt, cos, sin, exp); **table:** the same 64 taps from a constant \
             array; **dual Kawase:** a 5-tap pass down to half resolution, then an 8-tap \
             pass back up, their offsets scaled with the radius (one level each way: at \
             large radii it doesn't match the disk's look, but its cost is the same at any \
             radius). GPU p50 / p90."
                .into(),
        );
        self.out.push(String::new());
        let device = self.device().clone();
        let v = Variants::new(&device, self.target.queue(), picture);
        self.finish()?;
        self.out.push("| Radius | Size | Disk | Table | Dual Kawase |".into());
        self.out.push("| --- | --- | --- | --- | --- |".into());
        let group = v.bind(&device, &v.picture);
        for r in RADII {
            for (w, h) in SIZES {
                let target = |w: u32, h: u32| {
                    device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("bench blur target"),
                        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: EFFECT_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                };
                let full = target(w, h).create_view(&Default::default());
                let half_texture = target(w.div_ceil(2), h.div_ceil(2));
                let half = half_texture.create_view(&Default::default());
                let half_group = v.bind(&device, &half);
                // The radius in the target's uv, as cssToUV gives it at scale 1; Kawase's
                // offset is a third of it.
                let ruv = [r / w as f32, r / h as f32];
                let words: Vec<u8> = [ruv[0], ruv[1], ruv[0] / 3.0, ruv[1] / 3.0]
                    .iter()
                    .flat_map(|f| f.to_ne_bytes())
                    .collect();
                self.target.queue().write_buffer(&v.uniform, 0, &words);
                eprintln!("kms-probe: bench blur-variants: radius {r} at {w}x{h}");
                let disk = self.time_gpu(|enc| pass(enc, &full, &v.disk, &group))?;
                let table = self.time_gpu(|enc| pass(enc, &full, &v.table, &group))?;
                let kawase = self.time_gpu(|enc| {
                    pass(enc, &half, &v.down, &group);
                    pass(enc, &full, &v.up, &half_group);
                })?;
                let cell = |s: &Summary| format!("{:.2} / {:.2} ms", s.p50, s.p90);
                self.out.push(format!(
                    "| {r} | {w}x{h} | {} | {} | {} |",
                    cell(&disk),
                    cell(&table),
                    cell(&kawase)
                ));
                for (way, s) in [("disk", &disk), ("table", &table), ("dual kawase", &kawase)] {
                    let mut j = s.json();
                    j["radius"] = f64::from(r).into();
                    j["size"] = json!([w, h]);
                    self.row("effects", &format!("blur variant {way}"), j);
                }
            }
        }
        self.out.push(String::new());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_the_disk_normalized() {
        let taps = disk_taps();
        assert_eq!(taps.len(), 64);
        let sum: f32 = taps.iter().map(|t| t[2]).sum();
        assert!((sum - 1.0).abs() < 1e-5, "{sum}");
        // The outermost tap is at radius sqrt(63.5 / 64), and lighter than the first.
        let r = |t: &[f32; 3]| t[0].hypot(t[1]);
        assert!((r(&taps[63]) - (63.5f32 / 64.0).sqrt()).abs() < 1e-5);
        assert!(taps[63][2] < taps[0][2]);
        assert!(variants_source().contains("vec3f("));
    }
}
