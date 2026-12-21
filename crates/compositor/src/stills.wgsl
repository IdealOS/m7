// Curves drawn before, from the atlas they're kept in (see stills.rs): a quad of
// whole pixels, each a texel. The clip is already cut from it.

struct Globals {
    viewport: vec2<f32>, // physical pixels
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var atlas: texture_2d<f32>;

struct Instance {
    @location(0) rect: vec4<f32>,  // x, y, w, h (physical px)
    @location(1) at: vec4<f32>,    // its corner in the atlas (texels), 1 if in its own colours, unused
    @location(2) color: vec4<f32>, // linear, premultiplied
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) texel: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) own: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u)) * inst.rect.zw;
    let ndc = (inst.rect.xy + corner) / globals.viewport * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.texel = inst.at.xy + corner;
    out.color = inst.color;
    out.own = inst.at.z;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let t = textureLoad(atlas, vec2<i32>(in.texel), 0);
    // A plain colour's cell is white, so every channel holds how much of each pixel
    // it covers: its red in sRGB, whose steps are finer than alpha's below a quarter,
    // where a step on a dark ground would show.
    let covered = select(t.a, t.r, t.a < 0.25);
    return select(in.color * covered, t, in.own > 0.5);
}
