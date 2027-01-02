// A drawn frame to the two planes video is coded from: luma at the video's size, and
// chroma at half of it. BT.709, limited range.

struct Place {
    rect: vec4<f32>, // where it goes in the video: x, y, w, h (the video's pixels)
    part: vec4<f32>, // the part of the frame that goes there: x, y, w, h (its texels)
    texels: vec2<f32>, // the frame's size
    linear: f32, // 1 if sampling it gives linear light (an sRGB texture)
    _pad: f32,
};

@group(0) @binding(0) var<uniform> place: Place;
@group(0) @binding(1) var frame: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(vi & 1u) * 4.0 - 1.0, f32(vi >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// The frame's colour, as sRGB values, over a square of the video `size` pixels wide
// around `at`. Black outside the part of it shown.
fn colour(at: vec2<f32>, size: f32) -> vec3<f32> {
    let along = (at - place.rect.xy) / place.rect.zw;
    if any(along < vec2<f32>(0.0)) || any(along > vec2<f32>(1.0)) {
        return vec3<f32>(0.0);
    }
    let uv = (place.part.xy + along * place.part.zw) / place.texels;
    // Four samples, each of up to 2x2 texels: together the whole square's average, up to
    // one of 4x4. For a single texel they're all its middle, so nothing blurs.
    let wide = place.part.zw / place.rect.zw * size;
    let off = select(wide / 4.0, max(wide - 1.0, vec2<f32>(0.0)) / 2.0, wide < vec2<f32>(2.0)) / place.texels;
    let sum = textureSampleLevel(frame, samp, uv - off, 0.0).rgb
        + textureSampleLevel(frame, samp, uv + off, 0.0).rgb
        + textureSampleLevel(frame, samp, uv + vec2<f32>(off.x, -off.y), 0.0).rgb
        + textureSampleLevel(frame, samp, uv + vec2<f32>(-off.x, off.y), 0.0).rgb;
    let c = clamp(sum / 4.0, vec3<f32>(0.0), vec3<f32>(1.0));
    let encoded = select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
    return select(c, encoded, place.linear > 0.5);
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn fs_luma(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let y = luma(colour(pos.xy, 1.0));
    return vec4<f32>((16.0 + 219.0 * y) / 255.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_chroma(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let c = colour(pos.xy * 2.0, 2.0);
    let y = luma(c);
    let uv = vec2<f32>((c.b - y) / 1.8556, (c.r - y) / 1.5748);
    return vec4<f32>((128.0 + 224.0 * uv) / 255.0, 0.0, 1.0);
}
