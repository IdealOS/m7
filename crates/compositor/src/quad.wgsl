// Instanced rounded rectangles with optional border, anti-aliased with a signed
// distance field. One instance per rect; four vertices per instance as a strip.
// A rect's fill can be a linear gradient through up to four colours. `fs_fill` draws an opaque backdrop: the
// fill alone, with no corners, border or clip to work out on every pixel.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct Instance {
    @location(0) rect: vec4<f32>,         // x, y, w, h (physical px)
    @location(1) color: vec4<f32>,        // linear rgba; a gradient's first colour
    @location(2) border_color: vec4<f32>, // linear rgba
    @location(3) params: vec4<f32>,       // radius, border width, unused, unused
    @location(4) clip: vec4<f32>,         // x, y, w, h (physical px)
    @location(5) gradient: vec4<f32>,     // direction x, y, length (px), how many colours
    @location(6) color1: vec4<f32>,       // linear rgba; a gradient's second colour,
    @location(7) color2: vec4<f32>,       // third
    @location(8) color3: vec4<f32>,       // and fourth
    @location(9) stops: vec4<f32>,        // where along it each colour is, 0 to 1
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) size: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec4<f32>,
    @location(6) clip: vec4<f32>,
    @location(7) color1: vec4<f32>,
    @location(8) color2: vec4<f32>,
    @location(9) color3: vec4<f32>,
    @location(10) stops: vec4<f32>,
    // How far along the gradient (0 at its start, 1 at its end), and how many
    // colours it has (0 for none).
    @location(11) grad: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    // Expand by one pixel so the anti-aliased edge is not cut off.
    let pad = 1.0;
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let origin = inst.rect.xy - vec2<f32>(pad);
    let extent = inst.rect.zw + vec2<f32>(2.0 * pad);
    let world = origin + uv * extent;
    let ndc = world / globals.viewport * 2.0 - 1.0;

    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = world - inst.rect.xy;
    out.world = world;
    out.size = inst.rect.zw;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = inst.params;
    out.clip = inst.clip;
    out.color1 = inst.color1;
    out.color2 = inst.color2;
    out.color3 = inst.color3;
    out.stops = inst.stops;
    // Position along a gradient is linear across the rect, so working it out at the
    // corners and letting the rasteriser interpolate it is exact, and free.
    let g = inst.gradient;
    var t = 0.0;
    if (g.z > 0.0) {
        t = dot(out.local - inst.rect.zw * 0.5, g.xy) / g.z + 0.5;
    }
    out.grad = vec2<f32>(t, g.w);
    return out;
}

// Interleaved gradient noise: a fixed pattern in [0, 1) by screen pixel, so a
// partial frame redraws the very same pixels a full one would.
fn noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// How far `t` is from stop `a` to stop `b`, 0 to 1. Two stops at the same place
// make a hard edge: past it is all the way.
fn between(t: f32, a: f32, b: f32) -> f32 {
    return clamp((t - a) / max(b - a, 1e-6), 0.0, 1.0);
}

// The fill at this pixel. A gradient blends the two colours either side of it:
// before the first stop is the first colour, past the last the last. It is then
// dithered by up to half a step of the 8-bit target, which hides the bands a
// smooth gradient otherwise shows. The target is sRGB, so the noise is added in
// (roughly) sRGB terms: a square root stands in for the transfer function, which
// is close enough for noise.
fn fill(in: VOut) -> vec4<f32> {
    let n = in.grad.y;
    if (n < 1.5) {
        return in.color;
    }
    let t = in.grad.x;
    let at = in.stops;
    var c = mix(in.color, in.color1, between(t, at.x, at.y));
    if (n > 2.5 && t > at.y) {
        c = mix(in.color1, in.color2, between(t, at.y, at.z));
    }
    if (n > 3.5 && t > at.z) {
        c = mix(in.color2, in.color3, between(t, at.z, at.w));
    }
    let s = sqrt(max(c.rgb, vec3<f32>(0.0))) + vec3<f32>((noise(in.pos.xy) - 0.5) / 255.0);
    return vec4<f32>(s * s, c.a);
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
    let half = in.size * 0.5;
    let radius = min(in.params.x, min(half.x, half.y));
    let border = in.params.y;
    let d = sd_round_box(in.local - half, half, radius);

    let coverage = clamp(0.5 - d, 0.0, 1.0);
    var color = fill(in);
    if (border > 0.0) {
        // Inside the border band the fill fades to the border color.
        let inner = clamp(0.5 - (d + border), 0.0, 1.0);
        color = mix(in.border_color, color, inner);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}

// An opaque backdrop covering the whole target: its fill, nothing else.
@fragment
fn fs_fill(in: VOut) -> @location(0) vec4<f32> {
    return fill(in);
}
