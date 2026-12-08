// Instanced rounded rectangles with optional border, anti-aliased with a signed
// distance field. One instance per rect; four vertices per instance as a strip.
// A rect's fill can be a linear or radial gradient through up to eight colours,
// blended in premultiplied sRGB as CSS does. (A full-screen linear one is drawn by
// backdrop.wgsl instead, much more cheaply.)
//
// Three pipelines share this file, each with its own instance layout: vs_plain/
// fs_plain for a single colour, which is nearly every quad, vs_main/fs_main
// for a gradient, and vs_border/fs_border for a quad whose border is a gradient. The Pi 4's GPU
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
    // A transformed group's layer (see transform.rs): the map from where its
    // quads are to the frame, as a 2x2 matrix by columns and a translation; then
    // how much it scales lengths (sqrt of the determinant; 1 when untransformed)
    // and whether there's a transform at all; then the map back.
    xform: vec4<f32>,
    xlate: vec2<f32>,
    aa: f32,
    transformed: f32,
    inverse: vec4<f32>,
    inverse_t: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;

// A fragment's position on the frame, physical pixels: its position in the render
// target, which an alias of part of the frame starts at `globals.origin`.
fn frame_pos(pos: vec4<f32>) -> vec2<f32> {
    return pos.xy + globals.origin;
}

// Where a fragment is among the quads it's shading: on the frame, or inside a
// transformed group, mapped back to where the quad is before the transform. A
// uniform branch, so untransformed quads pay next to nothing.
fn quad_pos(pos: vec4<f32>) -> vec2<f32> {
    let p = frame_pos(pos);
    if (globals.transformed > 0.5) {
        return globals.inverse.xy * p.x + globals.inverse.zw * p.y + globals.inverse_t;
    }
    return p;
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
    @location(2) params: vec4<f32>,       // radius, border width, blur, kind (0 none, 1 linear, 2 radial, +2 repeating)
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
    // A pixel on the frame: more of the quad's own pixels where it's shrunk.
    let pad = 1.0 / min(globals.aa, 1.0);
    let uv = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let lo = max(rect.xy - vec2<f32>(pad), clip.xy);
    let hi = max(min(rect.xy + rect.zw + vec2<f32>(pad), clip.xy + clip.zw), lo);
    return mix(lo, hi, uv);
}

fn clip_position(local: vec2<f32>) -> vec4<f32> {
    var world = local;
    if (globals.transformed > 0.5) {
        world = globals.xform.xy * local.x + globals.xform.zw * local.y + globals.xlate;
    }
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
    // In frame pixels, so the edge stays a pixel wide however it's scaled.
    let d = sd_round_box(local - half, half, radius) * globals.aa;
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    var color = fill;
    if (border > 0.0) {
        // Inside the border band the fill fades to the border color.
        let inner = clamp(0.5 - (d + border * globals.aa), 0.0, 1.0);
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
    return shade(quad_pos(in.pos) - in.rect.xy, in.rect.zw, in.color, in.border_color, in.params);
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

// How far along a gradient of `kind` (1 linear, 2 radial) with `line` (as
// GradientInstance's) a pixel `local` from the top left of a rect `size` across
// is: 0 at its start, 1 at its end.
fn along(local: vec2<f32>, size: vec2<f32>, kind: f32, line: vec4<f32>) -> f32 {
    if (shape_of(kind) > 1.5) {
        // Radial: which ring it's on, 1 at the radii. A radius of 0 is, as in
        // CSS, a ring too small to see, so all of it is past the last stop.
        return length((local - line.xy) / max(line.zw, vec2<f32>(1e-6)));
    }
    if (line.z > 0.0) {
        return dot(local - size * 0.5, line.xy) / line.z + 0.5;
    }
    return 0.0;
}

// A kind's shape (1 linear, 2 radial) without its repeating: 3 is a repeating
// linear gradient, 4 a repeating radial one (KIND_REPEATING in render.rs).
fn shape_of(kind: f32) -> f32 {
    return select(kind, kind - 2.0, kind > 2.5);
}

// `t` along a gradient of `kind` whose stops run from `first` to `last`: for a
// repeating one, brought within that run, as it tiles the line; otherwise as is.
// A run of no length doesn't repeat.
fn repeated(t: f32, kind: f32, first: f32, last: f32) -> f32 {
    let run = last - first;
    if (kind < 2.5 || run <= 1e-6) {
        return t;
    }
    let u = t - first;
    return first + u - floor(u / run) * run;
}

// How far `t` is from stop `a` to stop `b`, 0 to 1. Two stops at the same place
// make a hard edge: past it is all the way.
fn between(t: f32, a: f32, b: f32) -> f32 {
    return clamp((t - a) / max(b - a, 1e-6), 0.0, 1.0);
}

// Which of a gradient's seven segments `t` is in, given its stops `sa` and `sb`:
// the last stop from the second on that it's past, or else the first segment.
// Stops past the last repeat it, so they're never past. Its result is the
// segment's index, 0 to 6, with the stops either end. Only that segment's two
// colours are then blended, so a pixel costs one blend and one division, not
// seven; the colour is exactly the one blending every segment in turn and keeping
// the last it's past would give.
struct Segment {
    i: u32,
    a: f32,
    b: f32,
};

fn segment(t: f32, sa: vec4<f32>, sb: vec4<f32>) -> Segment {
    var s = Segment(0u, sa.x, sa.y);
    if (t > sa.y) { s = Segment(1u, sa.y, sa.z); }
    if (t > sa.z) { s = Segment(2u, sa.z, sa.w); }
    if (t > sa.w) { s = Segment(3u, sa.w, sb.x); }
    if (t > sb.x) { s = Segment(4u, sb.x, sb.y); }
    if (t > sb.y) { s = Segment(5u, sb.y, sb.z); }
    if (t > sb.z) { s = Segment(6u, sb.z, sb.w); }
    return s;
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
        let along_t = along(quad_pos(in.pos) - in.rect.xy, in.rect.zw, in.params.w, in.line);
        let t = repeated(along_t, in.params.w, in.s0.x, in.s1.w);
        let s = segment(t, in.s0, in.s1);
        var lo = in.c0;
        var hi = in.c1;
        if (s.i == 1u) { lo = in.c1; hi = in.c2; }
        if (s.i == 2u) { lo = in.c2; hi = in.c3; }
        if (s.i == 3u) { lo = in.c3; hi = in.c4; }
        if (s.i == 4u) { lo = in.c4; hi = in.c5; }
        if (s.i == 5u) { lo = in.c5; hi = in.c6; }
        if (s.i == 6u) { lo = in.c6; hi = in.c7; }
        c = mix(lo, hi, between(t, s.a, s.b));
        dither = (noise(frame_pos(in.pos)) - 0.5) / 255.0;
    }
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(to_linear(c.rgb / c.a + vec3<f32>(dither)), c.a);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    return shade(quad_pos(in.pos) - in.rect.xy, in.rect.zw, fill(in), in.border_color, in.params.xyz);
}

// --- A gradient border --------------------------------------------------------------
//
// The fill and the border's gradient in one pass, so the edge between them is one
// anti-aliased blend with nothing behind showing through. Colours come as sRGB
// bytes, four to a u32 (red lowest), not premultiplied: see BorderInstance.

struct BorderInstance {
    @location(0) rect: vec4<f32>,
    // Radius, border width, the fill's kind of gradient and the border's (0 none,
    // 1 linear, 2 radial).
    @location(1) params: vec4<f32>,
    @location(2) clip: vec4<f32>,
    @location(3) line: vec4<f32>,
    @location(4) c0: vec4<u32>,
    @location(5) c1: vec4<u32>,
    @location(6) s0: vec4<f32>,
    @location(7) s1: vec4<f32>,
    // The border's gradient, laid out across the whole rect.
    @location(8) border_line: vec4<f32>,
    @location(9) b0: vec4<u32>,
    @location(10) b1: vec4<u32>,
    @location(11) bs0: vec4<f32>,
    @location(12) bs1: vec4<f32>,
    // 0 layered, 1 an image, 2 tiled; for an image, how far in it's sliced (px).
    @location(13) mode: vec4<f32>,
};

struct BorderOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    @location(1) @interpolate(flat, either) params: vec4<f32>,
    @location(2) @interpolate(flat, either) line: vec4<f32>,
    @location(3) @interpolate(flat, either) c0: vec4<u32>,
    @location(4) @interpolate(flat, either) c1: vec4<u32>,
    @location(5) @interpolate(flat, either) s0: vec4<f32>,
    @location(6) @interpolate(flat, either) s1: vec4<f32>,
    @location(7) @interpolate(flat, either) border_line: vec4<f32>,
    @location(8) @interpolate(flat, either) b0: vec4<u32>,
    @location(9) @interpolate(flat, either) b1: vec4<u32>,
    @location(10) @interpolate(flat, either) bs0: vec4<f32>,
    @location(11) @interpolate(flat, either) bs1: vec4<f32>,
    @location(12) @interpolate(flat, either) mode: vec4<f32>,
};

@vertex
fn vs_border(@builtin(vertex_index) vi: u32, inst: BorderInstance) -> BorderOut {
    var out: BorderOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.params = inst.params;
    out.line = inst.line;
    out.c0 = inst.c0;
    out.c1 = inst.c1;
    out.s0 = inst.s0;
    out.s1 = inst.s1;
    out.border_line = inst.border_line;
    out.b0 = inst.b0;
    out.b1 = inst.b1;
    out.bs0 = inst.bs0;
    out.bs1 = inst.bs1;
    out.mode = inst.mode;
    return out;
}

// A packed colour, premultiplied sRGB.
fn unpack(c: u32) -> vec4<f32> {
    let v = unpack4x8unorm(c);
    return vec4<f32>(v.rgb * v.a, v.a);
}

// The colour at `t` along a gradient with packed colours `a` and `b` (eight in
// all) at stops `sa` and `sb`, premultiplied sRGB: as fill() blends them.
// A repeating `kind` repeats it (see repeated()). Only the two colours of the
// segment it's in are unpacked.
fn ramp(along_t: f32, kind: f32, a: vec4<u32>, b: vec4<u32>, sa: vec4<f32>, sb: vec4<f32>) -> vec4<f32> {
    let t = repeated(along_t, kind, sa.x, sb.w);
    let s = segment(t, sa, sb);
    var lo = a.x;
    var hi = a.y;
    if (s.i == 1u) { lo = a.y; hi = a.z; }
    if (s.i == 2u) { lo = a.z; hi = a.w; }
    if (s.i == 3u) { lo = a.w; hi = b.x; }
    if (s.i == 4u) { lo = b.x; hi = b.y; }
    if (s.i == 5u) { lo = b.y; hi = b.z; }
    if (s.i == 6u) { lo = b.z; hi = b.w; }
    return mix(unpack(lo), unpack(hi), between(t, s.a, s.b));
}

// Where `x`, across a side `size` long with a border `width` wide at each end,
// samples an image sliced `slice` in from each end, as CSS's border-image
// stretches it: the ends of the border take the ends of the image, the middle the
// middle. Its second value is 0 where nothing is drawn: in the middle when the
// slices meet or cross, which leaves no middle piece.
fn sliced(x: f32, size: f32, width: f32, slice: f32) -> vec2<f32> {
    if (x < width) {
        return vec2<f32>(x / max(width, 1e-6) * slice, 1.0);
    }
    if (x > size - width) {
        return vec2<f32>(size - (size - x) / max(width, 1e-6) * slice, 1.0);
    }
    let middle = size - 2.0 * slice;
    let at = slice + (x - width) / max(size - 2.0 * width, 1e-6) * middle;
    return vec2<f32>(at, select(0.0, 1.0, middle > 0.0));
}

// Where `local`, from a rect's top left, falls in a background laid out across
// its padding box (`across`, `border` in from each side) and repeated, as CSS
// repeats a background image out over the border. Inside the padding box, where
// it is.
fn tile(local: vec2<f32>, across: vec2<f32>, border: f32) -> vec2<f32> {
    let p = local - vec2<f32>(border);
    return p - floor(p / across) * across;
}

@fragment
fn fs_border(in: BorderOut) -> @location(0) vec4<f32> {
    let local = quad_pos(in.pos) - in.rect.xy;
    let size = in.rect.zw;
    let half = size * 0.5;
    let radius = min(in.params.x, min(half.x, half.y));
    let border = in.params.y;
    let d = sd_round_box(local - half, half, radius);
    // How much of the pixel is inside the rect, and inside its border.
    let coverage = clamp(0.5 - d * globals.aa, 0.0, 1.0);
    let inner = clamp(0.5 - (d + border) * globals.aa, 0.0, 1.0);

    // Tiled, both gradients are laid out across the padding box and repeat out
    // over the border; otherwise across the rect.
    let tiled = in.mode.x > 1.5;
    var at = local;
    var across = size;
    if (tiled) {
        across = max(size - vec2<f32>(2.0 * border), vec2<f32>(1e-3));
        at = tile(local, across, border);
    }
    var fill = unpack(in.c0.x);
    if (in.params.z > 0.5) {
        fill = ramp(along(at, across, in.params.z, in.line), in.params.z, in.c0, in.c1, in.s0, in.s1);
    }
    // The border's gradient, sampled once: where depends on the mode, as does
    // whether it's needed at all. `weight` scales it (an image's border band).
    var p = at;
    var needed = d + border > -1.0;
    var weight = 1.0;
    if (!tiled && in.mode.x < 0.5) {
        // Layered, it's needed under a fill it shows through, too.
        needed = needed || fill.a < 1.0;
    } else if (!tiled) {
        // An image: the border is square whatever the radius, and lies over the
        // fill, which keeps it.
        let square = sd_round_box(local - half, half, 0.0);
        let band = clamp(0.5 - square, 0.0, 1.0) * (1.0 - clamp(0.5 - (square + border), 0.0, 1.0));
        let x = sliced(local.x, size.x, border, in.mode.y);
        let y = sliced(local.y, size.y, border, in.mode.z);
        p = vec2<f32>(x.x, y.x);
        needed = band > 0.0;
        weight = band * x.y * y.y;
    }
    var g = vec4<f32>(0.0);
    if (needed) {
        g = ramp(along(p, across, in.params.w, in.border_line), in.params.w, in.b0, in.b1, in.bs0, in.bs1);
    }

    var c = vec4<f32>(0.0);
    if (tiled) {
        // A background under a solid border, as CSS draws one: the border's
        // gradient is the fill's with the border's colour over it.
        let top = fill * inner;
        c = (top + g * (1.0 - inner)) * coverage;
    } else if (in.mode.x < 0.5) {
        // Layered: the border's gradient under the whole rect, the fill over it
        // inside the border.
        let top = fill * inner;
        c = (top + g * (1.0 - top.a)) * coverage;
    } else {
        let over = g * weight;
        c = over + fill * coverage * (1.0 - over.a);
    }
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    // Dithered as fill() is, then linear and not premultiplied, as the blend takes it.
    let dither = (noise(frame_pos(in.pos)) - 0.5) / 255.0;
    return vec4<f32>(to_linear(c.rgb / c.a + vec3<f32>(dither)), c.a);
}
