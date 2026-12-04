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

// Where instance `inst`'s corner `vi` goes on the frame, in clip space.
fn place(vi: u32, inst: Instance) -> vec4<f32> {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let world = inst.rect.xy + corner * inst.rect.zw;
    let ndc = world / globals.viewport * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    var out: VOut;
    out.pos = place(vi, inst);
    out.uv = inst.uv.xy + corner * inst.uv.zw;
    out.opacity = inst.params.x;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // The buffer holds premultiplied colour, so opacity scales all four channels.
    return textureSample(tex, samp, in.uv) * in.opacity;
}

// A buffer drawn scaled (a window animating), sampled linearly (see buffered.rs).
// Kept apart from the plain copy above, which the Pi's GPU runs over every pixel a
// frame redraws and which slows by about a tenth with this one's extra work.
struct VScaled {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
    // The part of the buffer, x0, y0, x1, y1, to keep samples in.
    @location(2) @interpolate(flat) bounds: vec4<f32>,
};

@vertex
fn vs_scaled(@builtin(vertex_index) vi: u32, inst: Instance) -> VScaled {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    var out: VScaled;
    out.pos = place(vi, inst);
    out.uv = inst.uv.xy + corner * inst.uv.zw;
    out.opacity = inst.params.x;
    out.bounds = vec4<f32>(inst.uv.xy, inst.uv.xy + inst.uv.zw);
    return out;
}

@fragment
fn fs_scaled(in: VScaled) -> @location(0) vec4<f32> {
    // Half a texel inside its part, so nothing from beyond it (an old, bigger
    // layer) bleeds in at the edges.
    let half = 0.5 / vec2<f32>(textureDimensions(tex));
    let uv = clamp(in.uv, in.bounds.xy + half, in.bounds.zw - half);
    return textureSample(tex, samp, uv) * in.opacity;
}
