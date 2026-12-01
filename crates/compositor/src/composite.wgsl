// The buffered compositor's one draw (see buffered.rs): part of a layer's buffer
// onto the frame. One instance per layer; four vertices per instance as a strip.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,   // where on the frame: x, y, w, h (physical px)
    @location(1) uv: vec4<f32>,     // which part of the buffer: x, y, w, h (0 to 1)
    @location(2) params: vec4<f32>, // opacity, unused...
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let world = inst.rect.xy + corner * inst.rect.zw;
    let ndc = world / globals.viewport * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = inst.uv.xy + corner * inst.uv.zw;
    out.opacity = inst.params.x;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // The buffer holds premultiplied colour, so opacity scales all four channels.
    return textureSample(tex, samp, in.uv) * in.opacity;
}
