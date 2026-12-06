// Instanced rounded rectangles with optional border, anti-aliased with a signed
// distance field. One instance per rect; four vertices per instance as a strip.
// A rect's fill can be a linear or radial gradient through up to eight colours,
// blended in premultiplied sRGB as CSS does. (A full-screen linear one is drawn by
// backdrop.wgsl instead, much more cheaply.)
//
// Two pipelines share this file, each with its own instance layout: vs_plain/
// fs_plain for a single colour, which is nearly every quad, and vs_main/fs_main
// for a gradient. The Pi 4's GPU
// interpolates each value passed from vertex to fragment in the fragment shader,
// per pixel, so nothing is interpolated: what's the same across the quad is
// flat, and where a pixel is within the quad comes from its screen position. That
// is exact wherever the quad is clipped, so a quad drawn in pieces (below) shades
// each pixel exactly as it would whole.
//
// Each quad is drawn only within its clip: the vertex shader shrinks it to the
// clip, so nothing outside is shaded (the renderer draws the parts of a quad
// that opaque quads in front leave showing, each as the quad clipped to it).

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

struct Instance {
    @location(0) rect: vec4<f32>,         // x, y, w, h (physical px)
    @location(1) color: vec4<f32>,        // linear rgba
    @location(2) border_color: vec4<f32>, // linear rgba
    @location(3) params: vec4<f32>,       // radius, border width, blur (a shadow), unused
    @location(4) clip: vec4<f32>,         // x, y, w, h (physical px)
};

// A gradient quad: 15 attributes, within the 16 a GPU need take; its first
// colour is c0, premultiplied sRGB like the rest, rather than `color`.
struct GradientInstance {
    @location(0) rect: vec4<f32>,         // x, y, w, h (physical px)
    @location(1) border_color: vec4<f32>, // linear rgba
    @location(2) params: vec4<f32>,       // radius, border width, blur, kind (0 none, 1 linear, 2 radial)
    @location(3) clip: vec4<f32>,         // x, y, w, h (physical px)
    // Linear: direction x, y, length (px), unused. Radial: centre x, y from the
    // rect's top left, radii x, y (px).
    @location(4) line: vec4<f32>,
    // Its colours, premultiplied sRGB; past its last, the last again.
    @location(5) c0: vec4<f32>,
    @location(6) c1: vec4<f32>,
    @location(7) c2: vec4<f32>,
    @location(8) c3: vec4<f32>,
    @location(9) c4: vec4<f32>,
    @location(10) c5: vec4<f32>,
    @location(11) c6: vec4<f32>,
    @location(12) c7: vec4<f32>,
    // Where along it each colour is: 0 at its start, 1 at its end, maybe past.
    @location(13) s0: vec4<f32>,
    @location(14) s1: vec4<f32>,
};

// Where vertex `vi` of a quad with `rect` and `clip` goes, physical pixels: its
// rect and a pixel round it, so the anti-aliased edge isn't cut off, within its
// clip. A quad wholly outside its clip collapses to nothing.
fn corner(vi: u32, rect: vec4<f32>, clip: vec4<f32>) -> vec2<f32> {
    let pad = 1.0;
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let lo = max(rect.xy - vec2<f32>(pad), clip.xy);
    let hi = max(min(rect.xy + rect.zw + vec2<f32>(pad), clip.xy + clip.zw), lo);
    return mix(lo, hi, uv);
}

fn clip_position(world: vec2<f32>) -> vec4<f32> {
    let ndc = world / globals.viewport * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

fn sd_round_box(p: vec2<f32>, half: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - half + vec2<f32>(r);
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// The colour at a pixel `local` from the rect's top left, `size` across, its fill
// `fill`: the border blended in and the edge anti-aliased. `params` is the radius,
// the border's width and the blur.
//
// A blur above 0 makes a soft shadow: the shape is the rect inset by the blur, and
// its edge, instead of a pixel wide, fades over the blur either side of it. The
// rect already reaches that far out, so the falloff ends at its edge. There's no
// border. This is an approximation of a Gaussian blur of the shape (smoothstep of
// the distance), which is close for a rounded box and needs no blur pass.
fn shade(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, border_color: vec4<f32>, params: vec3<f32>) -> vec4<f32> {
    let blur = params.z;
    if (blur > 0.0) {
        let half = max(size * 0.5 - vec2<f32>(blur), vec2<f32>(0.0));
        let radius = min(params.x, min(half.x, half.y));
        let d = sd_round_box(local - size * 0.5, half, radius);
        return vec4<f32>(fill.rgb, fill.a * (1.0 - smoothstep(-blur, blur, d)));
    }
    let half = size * 0.5;
    let radius = min(params.x, min(half.x, half.y));
    let border = params.y;
    let d = sd_round_box(local - half, half, radius);
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    var color = fill;
    if (border > 0.0) {
        // Inside the border band the fill fades to the border color.
        let inner = clamp(0.5 - (d + border), 0.0, 1.0);
        color = mix(border_color, color, inner);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}

// --- A single colour --------------------------------------------------------------

struct PlainOut {
    @builtin(position) pos: vec4<f32>,
    // The rect: x, y, w, h (physical px).
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    @location(1) @interpolate(flat, either) color: vec4<f32>,
    @location(2) @interpolate(flat, either) border_color: vec4<f32>,
    // Radius, border width and blur.
    @location(3) @interpolate(flat, either) params: vec3<f32>,
};

@vertex
fn vs_plain(@builtin(vertex_index) vi: u32, inst: Instance) -> PlainOut {
    var out: PlainOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = inst.params.xyz;
    return out;
}

@fragment
fn fs_plain(in: PlainOut) -> @location(0) vec4<f32> {
    return shade(frame_pos(in.pos) - in.rect.xy, in.rect.zw, in.color, in.border_color, in.params);
}

// --- A gradient -------------------------------------------------------------------

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    // As GradientInstance's.
    @location(1) @interpolate(flat, either) line: vec4<f32>,
    @location(2) @interpolate(flat, either) border_color: vec4<f32>,
    // Radius, border width, blur, and the kind of gradient.
    @location(3) @interpolate(flat, either) params: vec4<f32>,
    @location(4) @interpolate(flat, either) c0: vec4<f32>,
    @location(5) @interpolate(flat, either) c1: vec4<f32>,
    @location(6) @interpolate(flat, either) c2: vec4<f32>,
    @location(7) @interpolate(flat, either) c3: vec4<f32>,
    @location(8) @interpolate(flat, either) c4: vec4<f32>,
    @location(9) @interpolate(flat, either) c5: vec4<f32>,
    @location(10) @interpolate(flat, either) c6: vec4<f32>,
    @location(11) @interpolate(flat, either) c7: vec4<f32>,
    @location(12) @interpolate(flat, either) s0: vec4<f32>,
    @location(13) @interpolate(flat, either) s1: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: GradientInstance) -> VOut {
    var out: VOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.line = inst.line;
    out.border_color = inst.border_color;
    out.params = inst.params;
    out.c0 = inst.c0;
    out.c1 = inst.c1;
    out.c2 = inst.c2;
    out.c3 = inst.c3;
    out.c4 = inst.c4;
    out.c5 = inst.c5;
    out.c6 = inst.c6;
    out.c7 = inst.c7;
    out.s0 = inst.s0;
    out.s1 = inst.s1;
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

// The colour at `t` once past stop `a`: from `ca` there towards `cb` at `b`.
// Before `a`, `c` as it was. Stops past the last repeat it, so they change nothing.
fn past(c: vec4<f32>, t: f32, a: f32, b: f32, ca: vec4<f32>, cb: vec4<f32>) -> vec4<f32> {
    return select(c, mix(ca, cb, between(t, a, b)), t > a);
}

// sRGB to linear light, exactly. (The usual three-term polynomial is a few 8-bit
// steps out in dark colours, which shows next to the same colour drawn plain.)
fn to_linear(s: vec3<f32>) -> vec3<f32> {
    let c = clamp(s, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// The fill at this pixel, linear and not premultiplied, as shade() takes it. A
// gradient blends the two colours either side of it, premultiplied sRGB as in CSS:
// before the first stop is the first colour, past the last the last. It is then
// dithered by up to half a step of the 8-bit target, which hides the bands a
// smooth gradient otherwise shows; the target is sRGB, so the noise goes on before
// the colour is made linear.
fn fill(in: VOut) -> vec4<f32> {
    var c = in.c0;
    var dither = 0.0;
    if (in.params.w > 0.5) {
        // How far along the gradient this pixel is: 0 at its start, 1 at its end.
        let local = frame_pos(in.pos) - in.rect.xy;
        var t = 0.0;
        if (in.params.w > 1.5) {
            // Radial: which ring it's on, 1 at the radii. A radius of 0 is, as in
            // CSS, a ring too small to see, so all of it is past the last stop.
            t = length((local - in.line.xy) / max(in.line.zw, vec2<f32>(1e-6)));
        } else if (in.line.z > 0.0) {
            t = dot(local - in.rect.zw * 0.5, in.line.xy) / in.line.z + 0.5;
        }
        c = mix(in.c0, in.c1, between(t, in.s0.x, in.s0.y));
        c = past(c, t, in.s0.y, in.s0.z, in.c1, in.c2);
        c = past(c, t, in.s0.z, in.s0.w, in.c2, in.c3);
        c = past(c, t, in.s0.w, in.s1.x, in.c3, in.c4);
        c = past(c, t, in.s1.x, in.s1.y, in.c4, in.c5);
        c = past(c, t, in.s1.y, in.s1.z, in.c5, in.c6);
        c = past(c, t, in.s1.z, in.s1.w, in.c6, in.c7);
        dither = (noise(frame_pos(in.pos)) - 0.5) / 255.0;
    }
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(to_linear(c.rgb / c.a + vec3<f32>(dither)), c.a);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return shade(frame_pos(in.pos) - in.rect.xy, in.rect.zw, fill(in), in.border_color, in.params.xyz);
}
