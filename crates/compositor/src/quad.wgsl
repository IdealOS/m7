// Instanced rounded rectangles with optional border, anti-aliased with a signed
// distance field. One instance per rect; four vertices per instance as a strip.
// A rect's fill can be a linear gradient through up to four colours. (A
// full-screen one is drawn by backdrop.wgsl instead, much more cheaply.)
//
// Two pipelines share this file: vs_plain/fs_plain for a single colour, which is
// nearly every quad, and vs_main/fs_main for a gradient. The Pi 4's GPU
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
    @location(1) color: vec4<f32>,        // linear rgba; a gradient's first colour
    @location(2) border_color: vec4<f32>, // linear rgba
    @location(3) params: vec4<f32>,       // radius, border width, blur (a shadow), unused
    @location(4) clip: vec4<f32>,         // x, y, w, h (physical px)
    @location(5) gradient: vec4<f32>,     // direction x, y, length (px), how many colours
    @location(6) color1: vec4<f32>,       // linear rgba; a gradient's second colour,
    @location(7) color2: vec4<f32>,       // third
    @location(8) color3: vec4<f32>,       // and fourth
    @location(9) stops: vec4<f32>,        // where along it each colour is, 0 to 1
};

// Where vertex `vi` of the quad goes, physical pixels: its rect and a pixel round
// it, so the anti-aliased edge isn't cut off, within its clip. A quad wholly
// outside its clip collapses to nothing.
fn corner(vi: u32, inst: Instance) -> vec2<f32> {
    let pad = 1.0;
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let lo = max(inst.rect.xy - vec2<f32>(pad), inst.clip.xy);
    let hi = max(min(inst.rect.xy + inst.rect.zw + vec2<f32>(pad), inst.clip.xy + inst.clip.zw), lo);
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
    out.pos = clip_position(corner(vi, inst));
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
    // The gradient's direction (a unit vector) and length (px).
    @location(1) @interpolate(flat, either) line: vec3<f32>,
    @location(3) @interpolate(flat, either) color: vec4<f32>,
    @location(4) @interpolate(flat, either) border_color: vec4<f32>,
    // Radius, border width, how many colours the gradient has, and blur.
    @location(5) @interpolate(flat, either) params: vec4<f32>,
    @location(6) @interpolate(flat, either) color1: vec4<f32>,
    @location(7) @interpolate(flat, either) color2: vec4<f32>,
    @location(8) @interpolate(flat, either) color3: vec4<f32>,
    @location(9) @interpolate(flat, either) stops: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    var out: VOut;
    out.pos = clip_position(corner(vi, inst));
    out.rect = inst.rect;
    out.line = inst.gradient.xyz;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = vec4<f32>(inst.params.xy, inst.gradient.w, inst.params.z);
    out.color1 = inst.color1;
    out.color2 = inst.color2;
    out.color3 = inst.color3;
    out.stops = inst.stops;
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
    let n = in.params.z;
    if (n < 1.5) {
        return in.color;
    }
    // How far along the gradient this pixel is: 0 at its start, 1 at its end.
    var t = 0.0;
    if (in.line.z > 0.0) {
        t = dot(frame_pos(in.pos) - in.rect.xy - in.rect.zw * 0.5, in.line.xy) / in.line.z + 0.5;
    }
    let at = in.stops;
    var c = mix(in.color, in.color1, between(t, at.x, at.y));
    if (n > 2.5 && t > at.y) {
        c = mix(in.color1, in.color2, between(t, at.y, at.z));
    }
    if (n > 3.5 && t > at.z) {
        c = mix(in.color2, in.color3, between(t, at.z, at.w));
    }
    let s = sqrt(max(c.rgb, vec3<f32>(0.0))) + vec3<f32>((noise(frame_pos(in.pos)) - 0.5) / 255.0);
    return vec4<f32>(s * s, c.a);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return shade(frame_pos(in.pos) - in.rect.xy, in.rect.zw, fill(in), in.border_color, in.params.xyw);
}
