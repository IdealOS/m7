// Effect groups (see groups.rs): appended to image.wgsl, whose vertex shader
// places them, transform and all. A group's texture holds premultiplied colour;
// `params.w` is its opacity, and for a blend, `params.x` which mode.

fn clipped(in: VOut) -> bool {
    let c = in.clip;
    return in.world.x < c.x || in.world.y < c.y || in.world.x > c.x + c.z || in.world.y > c.y + c.w;
}

@fragment
fn fs_group(in: VOut) -> @location(0) vec4<f32> {
    if (clipped(in)) {
        discard;
    }
    var uv = in.uv.xy + in.local / in.size * in.uv.zw;
    // Enlarged (`params.x`): a texel's middle, so it's all that texel's colour.
    let texels = vec2<f32>(textureDimensions(tex));
    uv = select(uv, (floor(uv * texels) + 0.5) / texels, in.params.x > 0.5);
    return textureSample(tex, samp, uv) * in.params.w;
}

// What's beneath a blended group, the target's own size.
@group(2) @binding(0) var under: texture_2d<f32>;

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let high = 1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, v * 12.92, v <= vec3<f32>(0.0031308));
}

fn to_linear(v: vec3<f32>) -> vec3<f32> {
    let high = pow((v + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, v / 12.92, v <= vec3<f32>(0.04045));
}

fn straight(c: vec4<f32>) -> vec3<f32> {
    return c.rgb / max(c.a, 1e-4);
}

// CSS's blend functions, on sRGB values as browsers and design tools have them:
// `b` beneath, `s` on top.
fn blended(mode: u32, b: vec3<f32>, s: vec3<f32>) -> vec3<f32> {
    if (mode == 1u) {
        return b * s;
    } else if (mode == 2u) {
        return b + s - b * s;
    } else if (mode == 3u) {
        return select(1.0 - 2.0 * (1.0 - b) * (1.0 - s), 2.0 * b * s, b <= vec3<f32>(0.5));
    } else if (mode == 4u) {
        return min(b, s);
    } else if (mode == 5u) {
        return max(b, s);
    }
    return s;
}

// Replaces what's there, which it reads from `under`, a copy. The mix by alpha is
// done in linear light, as everything else here is blended.
@fragment
fn fs_blend(in: VOut) -> @location(0) vec4<f32> {
    if (clipped(in)) {
        discard;
    }
    let uv = in.uv.xy + in.local / in.size * in.uv.zw;
    let s = textureSample(tex, samp, uv) * in.params.w;
    let b = textureLoad(under, vec2<i32>(in.pos.xy), 0);
    let mixed = to_linear(blended(u32(in.params.x + 0.5), to_srgb(straight(b)), to_srgb(straight(s))));
    let rgb = s.rgb * (1.0 - b.a) + b.rgb * (1.0 - s.a) + mixed * (s.a * b.a);
    return vec4<f32>(rgb, s.a + b.a * (1.0 - s.a));
}

// Over the whole target: how much of a group its mask, in `tex`, lets show. The
// pipeline multiplies what's there by it.
@vertex
fn vs_mask(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_mask_alpha(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, textureLoad(tex, vec2<i32>(pos.xy), 0).a);
}

// By how light the mask is, on sRGB values as in browsers; see-through is black.
@fragment
fn fs_mask_luminance(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let m = textureLoad(tex, vec2<i32>(pos.xy), 0);
    let light = dot(to_srgb(straight(m)), vec3<f32>(0.2126, 0.7152, 0.0722));
    return vec4<f32>(0.0, 0.0, 0.0, light * m.a);
}
