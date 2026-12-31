// NV12 or P010 video to RGBA: one full-target triangle sampling the luma plane (R8 or
// R16) and the half-size chroma plane (RG8 or RG16: Cb, Cr), through the affine matrix yuv.rs works out
// for the frame's colour matrix and range. The target is sRGB, so the gamma-encoded
// R'G'B' the matrix gives is written as the linear value that encodes back to it:
// the stored bytes are the video's own, as an image's are.

struct Params {
    // Columns: what luma, Cb and Cr each add to R, G and B, then the constant.
    m: mat4x4<f32>,
};

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> params: Params;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VOut {
    // A triangle covering the target: (0,0), (2,0), (0,2) in uv.
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    var out: VOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    let y = textureSample(luma, samp, in.uv).r;
    let cbcr = textureSample(chroma, samp, in.uv).rg;
    let rgb = clamp((params.m * vec4<f32>(y, cbcr, 1.0)).rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(to_linear(rgb), 1.0);
}
