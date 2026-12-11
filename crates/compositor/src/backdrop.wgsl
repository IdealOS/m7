// The backdrop (see backdrop.rs): triangles whose corners carry the colour there,
// which the rasteriser blends between, so all that's left per pixel is the dither.
// It covers the whole target and is opaque, so it blends with nothing.
//
// With grain (fs_grain), still film-like noise goes over it too: a fixed pattern by
// physical pixel, so it never moves and a partial frame redraws exactly what a full
// one would. Without (fs_main), none of its work is done.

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
    @location(3) grain: vec4<f32>, // the most the grain moves each channel
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) amp: vec4<f32>,
};

// A corner's place in clip space.
fn clip_pos(pos: vec2<f32>) -> vec4<f32> {
    let ndc = pos / globals.viewport * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@vertex
fn vs_main(v: VIn) -> VOut {
    var out: VOut;
    out.pos = clip_pos(v.pos);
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

struct GrainOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) amp: vec4<f32>,
    @location(2) grain: vec4<f32>,
};

@vertex
fn vs_grain(v: VIn) -> GrainOut {
    return GrainOut(clip_pos(v.pos), v.color, v.amp, v.grain);
}

// A PCG hash (Jarkko and Olano, "Hash Functions for GPU Rendering", 2020).
fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// Grain at pixel `p`: white noise, unlike the dither's pattern, which shows its
// lines when it's this strong. The sum of two uniform halves of one hash, so it's
// triangular in [-1, 1]: most pixels near the colour, few far off, like film.
fn grain(p: vec2<f32>) -> f32 {
    let q = vec2<u32>(max(floor(p), vec2<f32>(0.0)));
    let h = pcg(q.x + pcg(q.y));
    let a = f32(h & 0xffffu) / 65535.0;
    let b = f32(h >> 16u) / 65535.0;
    return a + b - 1.0;
}

@fragment
fn fs_grain(in: GrainOut) -> @location(0) vec4<f32> {
    let p = frame_pos(in.pos);
    return in.color + (noise(p) * 2.0 - 1.0) * in.amp + grain(p) * in.grain;
}

// A still backdrop, once drawn whole into a texture of the frame's size (see
// render.rs, `BackdropCache`): a pixel is that texture's pixel, so all of the
// above, its many small triangles and its hashes, isn't done again each frame.
@group(1) @binding(0) var cached: texture_2d<f32>;

// One triangle over the whole frame (and past it), by vertex index.
@vertex
fn vs_cached(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return clip_pos(corner * globals.viewport);
}

@fragment
fn fs_cached(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(cached, vec2<i32>(frame_pos(pos)), 0);
}
