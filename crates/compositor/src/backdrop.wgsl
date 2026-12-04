// The backdrop (see backdrop.rs): triangles whose corners carry the colour there,
// which the rasteriser blends between, so all that's left per pixel is the dither.
// It covers the whole target and is opaque, so it blends with nothing.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    origin: vec2<f32>, // the target's corner on the frame: non-zero for an alias
};

@group(0) @binding(0) var<uniform> globals: Globals;

// A fragment's position on the frame, physical pixels: its position in the render
// target, which an alias of part of the frame starts at `globals.origin`.
fn frame_pos(pos: vec4<f32>) -> vec2<f32> {
    return pos.xy + globals.origin;
}

struct VIn {
    @location(0) pos: vec2<f32>,   // physical px
    @location(1) color: vec4<f32>, // linear rgba
    @location(2) amp: vec4<f32>,   // the most the dither moves each channel
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) amp: vec4<f32>,
};

@vertex
fn vs_main(v: VIn) -> VOut {
    let ndc = v.pos / globals.viewport * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.color = v.color;
    out.amp = v.amp;
    return out;
}

// Interleaved gradient noise, as in quad.wgsl: a fixed pattern in [0, 1) by screen
// pixel, so a partial frame redraws the very same pixels a full one would.
fn noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return in.color + (noise(frame_pos(in.pos)) * 2.0 - 1.0) * in.amp;
}
