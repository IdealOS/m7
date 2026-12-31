// Video in columns to RGBA (yuv.rs, ColumnConverter): a strip of the picture for each
// column, sampling the column's luma and its half-size chroma. As in nv12.wgsl, the
// target is sRGB, so the video's R'G'B' is written as the linear value that encodes
// back to it.

struct Params {
    // Columns: what luma, Cb and Cr each add to R, G and B, then the constant.
    m: mat4x4<f32>,
    // A column's width in pictures, then its size in samples.
    column: vec4<f32>,
};

@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var<uniform> params: Params;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    // Across and down the column.
    @location(0) uv: vec2<f32>,
};

// The instance is the column's number. The last may run past the picture's edge: what
// does is cut off.
@vertex
fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> VOut {
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    let x = (f32(n) + uv.x) * params.column.x;
    return VOut(vec4<f32>(x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn rgb(y: f32, cb: f32, cr: f32) -> vec4<f32> {
    let c = clamp((params.m * vec4<f32>(y, cb, cr, 1.0)).rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, c / 12.92, c <= vec3<f32>(0.04045)), 1.0);
}

@fragment
fn fs_eight(in: VOut) -> @location(0) vec4<f32> {
    let c = textureSample(chroma, samp, in.uv).rg;
    return rgb(textureSample(luma, samp, in.uv).r, c.x, c.y);
}

// Three 10-bit samples to a texel, so the filtering is by hand.
fn ten(t: texture_2d<f32>, x: i32, y: i32) -> f32 {
    return textureLoad(t, vec2<i32>(x / 3, y), 0)[x % 3];
}

@fragment
fn fs_ten(in: VOut) -> @location(0) vec4<f32> {
    let size = params.column.yz;
    let at = clamp(in.uv * size - 0.5, vec2<f32>(0.0), size - 1.0);
    let p = vec2<i32>(at);
    let q = min(p + 1, vec2<i32>(size) - 1);
    let f = fract(at);
    let y = mix(
        mix(ten(luma, p.x, p.y), ten(luma, q.x, p.y), f.x),
        mix(ten(luma, p.x, q.y), ten(luma, q.x, q.y), f.x),
        f.y,
    );
    let c = p / 2;
    // A 10-bit code is four times the 8-bit one the matrix is for: 1023 is 255.75.
    let k = 1023.0 / 1020.0;
    return rgb(y * k, ten(chroma, c.x * 2, c.y) * k, ten(chroma, c.x * 2 + 1, c.y) * k);
}
