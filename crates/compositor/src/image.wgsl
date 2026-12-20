// Textured quads for images, with rounded corners and the same clipping as quads.
// One instance per image; four vertices per instance as a strip.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    _origin: vec2<f32>,
    // A transformed group's map from where its images are to the frame (see
    // quad.wgsl).
    xform: vec4<f32>,
    xlate: vec2<f32>,
    aa: f32,
    transformed: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,   // x, y, w, h (physical px)
    @location(1) params: vec4<f32>, // radius, flip (1: rows bottom up), premultiplied (1), exact (1: one texel a pixel, square)
    @location(2) clip: vec4<f32>,   // x, y, w, h (physical px)
    @location(3) uv: vec4<f32>,     // the part of the texture drawn: x, y, w, h in 0..1
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) size: vec2<f32>,
    @location(3) params: vec4<f32>,
    @location(4) clip: vec4<f32>,
    @location(5) uv: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    // A pixel round it inside a transform, whose edges aren't on pixel lines.
    var pad = 0.0;
    if (globals.transformed > 0.5) {
        pad = 1.0 / min(globals.aa, 1.0);
    }
    let world = inst.rect.xy - vec2<f32>(pad) + uv * (inst.rect.zw + vec2<f32>(2.0 * pad));
    var screen = world;
    if (globals.transformed > 0.5) {
        screen = globals.xform.xy * world.x + globals.xform.zw * world.y + globals.xlate;
    }
    let ndc = screen / globals.viewport * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = world - inst.rect.xy;
    out.world = world;
    out.size = inst.rect.zw;
    out.params = inst.params;
    out.clip = inst.clip;
    out.uv = inst.uv;
    return out;
}

fn sd_round_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let c = in.clip;
    if (in.world.x < c.x || in.world.y < c.y || in.world.x > c.x + c.z || in.world.y > c.y + c.w) {
        discard;
    }
    if (in.params.w > 0.5) {
        // A canvas's picture one texel to a pixel, square: the texel itself.
        var texel = textureLoad(tex, vec2<i32>(floor(in.local)), 0);
        if (texel.a > 0.0) {
            texel = vec4<f32>(texel.rgb / texel.a, texel.a);
        }
        return texel;
    }
    let half = in.size * 0.5;
    let radius = min(in.params.x, min(half.x, half.y));
    let d = sd_round_box(in.local - half, half, radius);
    let coverage = clamp(0.5 - d * globals.aa, 0.0, 1.0);
    // A part of the texture when `fit: cover` crops it, else all of it.
    var uv = in.uv.xy + in.local / in.size * in.uv.zw;
    if (in.params.y > 0.5) {
        // A frame OpenGL drew: its first row is the bottom one.
        uv.y = 1.0 - uv.y;
    }
    var color = textureSample(tex, samp, uv);
    if (in.params.z > 0.5 && color.a > 0.0) {
        // A picture the renderer drew over transparent: premultiplied.
        color = vec4<f32>(color.rgb / color.a, color.a);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}
