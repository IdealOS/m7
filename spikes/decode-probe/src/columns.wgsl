// One column of a frame from the HEVC decoder (hevc.rs), drawn as a strip of the
// picture. Limited range BT.709 to RGB.

// The strip's left and right in the picture (0..1), the samples across the column,
// and the picture's rows.
@group(0) @binding(3) var<uniform> column: vec4<f32>;
@group(0) @binding(0) var luma: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VOut {
    // A strip of two triangles.
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u));
    let x = mix(column.x, column.y, uv.x);
    return VOut(vec4<f32>(x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn rgb(y: f32, cb: f32, cr: f32) -> vec4<f32> {
    let l = (y - 16.0 / 255.0) * 255.0 / 219.0;
    let b = (cb - 128.0 / 255.0) * 255.0 / 224.0;
    let r = (cr - 128.0 / 255.0) * 255.0 / 224.0;
    let c = clamp(vec3<f32>(l + 1.5748 * r, l - 0.1873 * b - 0.4681 * r, l + 1.8556 * b), vec3<f32>(0.0), vec3<f32>(1.0));
    let hi = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(hi, c / 12.92, c <= vec3<f32>(0.04045)), 1.0);
}

@fragment
fn fs_eight(in: VOut) -> @location(0) vec4<f32> {
    let c = textureSample(chroma, samp, in.uv).rg;
    return rgb(textureSample(luma, samp, in.uv).r, c.x, c.y);
}

// Three 10-bit samples to a texel: the filtering is by hand.
fn ten(t: texture_2d<f32>, x: i32, y: i32) -> f32 {
    return textureLoad(t, vec2<i32>(x / 3, y), 0)[x % 3];
}

@fragment
fn fs_ten(in: VOut) -> @location(0) vec4<f32> {
    let size = column.zw;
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
    // 10-bit codes are four times the 8-bit ones: 1023 to 255.75.
    let k = 1023.0 / 1020.0;
    return rgb(y * k, ten(chroma, c.x * 2, c.y) * k, ten(chroma, c.x * 2 + 1, c.y) * k);
}
