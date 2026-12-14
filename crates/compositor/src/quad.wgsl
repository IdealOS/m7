// Instanced rounded rectangles with optional border, anti-aliased with a signed
// distance field. One instance per rect; four vertices per instance as a strip.
// A rect's fill can be a linear or radial gradient through up to eight colours,
// blended in premultiplied sRGB as CSS does. (A full-screen linear one is drawn by
// backdrop.wgsl instead, much more cheaply.) A gradient's fill can have grain over
// it (noise.wgsl's, which the renderer puts before this file); a flat colour with
// grain is drawn as a gradient of one colour.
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
    @location(3) params: vec4<f32>,       // radius, border width (-1: an inset shadow), blur (a shadow), unused
    @location(4) clip: vec4<f32>,         // x, y, w, h (physical px)
};

// A gradient quad, as the vertex shader reads it: the first five of its sixteen
// vec4s. The fragment shader reads the rest, its colours and stops, from the
// instance buffer (Gradient, below).
struct GradientInstance {
    @location(0) rect: vec4<f32>,         // x, y, w, h (physical px)
    @location(1) border_color: vec4<f32>, // linear rgba
    @location(2) params: vec4<f32>,       // radius, border width, blur, kind (0 none, 1 linear, 2 radial, +2 repeating)
    @location(3) clip: vec4<f32>,         // x, y, w, h (physical px)
    // Linear: direction x, y, length (px), unused. Radial: centre x, y from the
    // rect's top left, radii x, y (px).
    @location(4) line: vec4<f32>,
};

// A gradient quad whole, as the instance buffer holds it: GradientInstance, then
// its colours, premultiplied sRGB (past its last, the last again; with no
// gradient, its colour is the first), then where along it each colour is: 0 at
// its start, 1 at its end, maybe past; then its effects: how much grain (0 to 1)
// goes over its fill, and nothing yet.
struct Gradient {
    rect: vec4<f32>,
    border_color: vec4<f32>,
    params: vec4<f32>,
    clip: vec4<f32>,
    line: vec4<f32>,
    colors: array<vec4<f32>, 8>,
    stops: array<vec4<f32>, 2>,
    effects: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> gradients: array<Gradient>;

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

// A quad's radius param: the radius (physical px), plus CORNER_UNIT for each
// corner that's square whatever the radius, as bits: 1 top left, 2 top right, 4
// bottom right, 8 bottom left (render.rs's `packed_radius`).
const CORNER_UNIT: f32 = 8192.0;

// The radius of the corner nearest `p` (from the rect's centre) in `packed`.
fn corner_radius(packed: f32, p: vec2<f32>) -> f32 {
    let mask = u32(max(floor(packed / CORNER_UNIT), 0.0));
    let r = packed - f32(mask) * CORNER_UNIT;
    var bit = 0u;
    if (p.y < 0.0) {
        bit = select(1u, 0u, p.x < 0.0);
    } else {
        bit = select(2u, 3u, p.x < 0.0);
    }
    return select(r, 0.0, ((mask >> bit) & 1u) == 1u);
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
//
// A border width of -1 makes an inset shadow (see inset_shadow).
fn shade(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, border_color: vec4<f32>, params: vec3<f32>) -> vec4<f32> {
    if (params.y < 0.0) {
        return inset_shadow(local, size, fill, border_color.xyz, params);
    }
    let blur = params.z;
    if (blur > 0.0) {
        let half = max(size * 0.5 - vec2<f32>(blur), vec2<f32>(0.0));
        let radius = min(corner_radius(params.x, local - size * 0.5), min(half.x, half.y));
        let d = sd_round_box(local - size * 0.5, half, radius);
        return vec4<f32>(fill.rgb, fill.a * (1.0 - smoothstep(-blur, blur, d)));
    }
    let half = size * 0.5;
    let radius = min(corner_radius(params.x, local - half), min(half.x, half.y));
    let border = params.y;
    // Well inside the rect, clear of its corners, its border and a pixel of
    // anti-aliasing, it's the fill, exactly as below works out: most of a
    // big rect's pixels, so they skip the distance field.
    let inset = max(radius, border) + 1.0 / globals.aa;
    if (all(abs(local - half) < half - vec2<f32>(inset))) {
        return fill;
    }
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

// An inset shadow, as CSS draws one: inside the rect (a padding box), clipped to
// its rounded shape, `fill` everywhere but a clear middle, which is the rect's
// shape shrunk by the spread and moved by the offset (`inner`: x, y, spread). The
// middle's edge fades over the blur either side of it, as an outer shadow's does,
// or is a pixel wide with no blur. The rect's own edge is anti-aliased.
fn inset_shadow(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, inner: vec3<f32>, params: vec3<f32>) -> vec4<f32> {
    let half = size * 0.5;
    let p = local - half;
    let radius = min(corner_radius(params.x, p), min(half.x, half.y));
    let coverage = clamp(0.5 - sd_round_box(p, half, radius) * globals.aa, 0.0, 1.0);
    let middle = max(half - vec2<f32>(inner.z), vec2<f32>(0.0));
    let q = p - inner.xy;
    let r = min(max(corner_radius(params.x, q) - inner.z, 0.0), min(middle.x, middle.y));
    let d = sd_round_box(q, middle, r);
    let blur = params.z;
    var shadow: f32;
    if (blur > 0.0) {
        shadow = smoothstep(-blur, blur, d);
    } else {
        shadow = clamp(0.5 + d * globals.aa, 0.0, 1.0);
    }
    return vec4<f32>(fill.rgb, fill.a * shadow * coverage);
}

// --- A single colour --------------------------------------------------------------

struct PlainOut {
    @builtin(position) pos: vec4<f32>,
    // The rect: x, y, w, h (physical px).
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    @location(1) @interpolate(flat, either) color: vec4<f32>,
    @location(2) @interpolate(flat, either) border_color: vec4<f32>,
    // Radius, border width and blur; then 1 for a piece wholly inside the quad's
    // fill, clear of its corners, border and edge (render.rs's `solid_part`).
    @location(3) @interpolate(flat, either) params: vec4<f32>,
};

@vertex
fn vs_plain(@builtin(vertex_index) vi: u32, inst: Instance) -> PlainOut {
    var out: PlainOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.color = inst.color;
    out.border_color = inst.border_color;
    out.params = inst.params;
    return out;
}

@fragment
fn fs_plain(in: PlainOut) -> @location(0) vec4<f32> {
    // Inside the fill, every pixel is the fill, exactly as shade() finds after
    // working out where it is: most of a big quad's pixels, which the Pi then
    // shades for next to nothing. The branch is the same for the whole draw.
    if (in.params.w > 0.5) {
        return in.color;
    }
    return shade(quad_pos(in.pos) - in.rect.xy, in.rect.zw, in.color, in.border_color, in.params.xyz);
}

// --- A gradient -------------------------------------------------------------------

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    // As GradientInstance's.
    @location(1) @interpolate(flat, either) line: vec4<f32>,
    // Radius, border width, blur, and the kind of gradient.
    @location(2) @interpolate(flat, either) params: vec4<f32>,
    // Which instance it is, in `gradients`. Only these few values are passed on:
    // the Pi 4 loads every one at the start of the fragment shader and keeps it,
    // and with all fifteen vec4s it had too few registers left to run four
    // threads. The colours and stops are read when needed, and only the two
    // colours a pixel blends.
    @location(3) @interpolate(flat, either) instance: u32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32, inst: GradientInstance) -> VOut {
    var out: VOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.line = inst.line;
    out.params = inst.params;
    out.instance = ii;
    return out;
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

// Grain of `amount` over a quad at `rect` at fragment `pos`, in sRGB (see
// noise.wgsl's grain_srgb). It's keyed to where the pixel is in the quad, from
// its corner rounded to a whole pixel, not to where it is on the frame, so the
// grain moves with the quad: a window dragged across the screen carries its
// grain along rather than sliding over it. Within a transformed group, it's
// where the pixel is before the transform.
fn quad_grain(pos: vec4<f32>, rect: vec4<f32>, amount: f32) -> f32 {
    if (amount <= 0.0) {
        return 0.0;
    }
    return grain_srgb(quad_pos(pos) - round(rect.xy), amount);
}

// The fill at this pixel, linear and not premultiplied, as shade() takes it. A
// gradient blends the two colours either side of it, premultiplied sRGB as in CSS:
// before the first stop is the first colour, past the last the last. It is then
// dithered by up to half a step of the 8-bit target, which hides the bands a
// smooth gradient otherwise shows, and grained if it has grain; the target is
// sRGB, so the noise goes on before the colour is made linear.
fn fill(in: VOut) -> vec4<f32> {
    var c: vec4<f32>;
    var dither = 0.0;
    if (in.params.w > 0.5) {
        let stops = gradients[in.instance].stops;
        let along_t = along(quad_pos(in.pos) - in.rect.xy, in.rect.zw, in.params.w, in.line);
        let t = repeated(along_t, in.params.w, stops[0].x, stops[1].w);
        let s = segment(t, stops[0], stops[1]);
        let lo = gradients[in.instance].colors[s.i];
        let hi = gradients[in.instance].colors[s.i + 1u];
        c = mix(lo, hi, between(t, s.a, s.b));
        dither = (noise(frame_pos(in.pos)) - 0.5) / 255.0;
    } else {
        c = gradients[in.instance].colors[0];
    }
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let noisy = dither + quad_grain(in.pos, in.rect, gradients[in.instance].effects.x);
    return vec4<f32>(to_linear(c.rgb / c.a + vec3<f32>(noisy)), c.a);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // A border's colour only where there's a border, which a gradient quad has
    // only while plain quads are off; or an inset shadow's middle.
    var border_color = vec4<f32>(0.0);
    if (in.params.y != 0.0) {
        border_color = gradients[in.instance].border_color;
    }
    return shade(quad_pos(in.pos) - in.rect.xy, in.rect.zw, fill(in), border_color, in.params.xyz);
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
};

// A border quad whole, as the instance buffer holds it: BorderInstance, then the
// fill's gradient (its line, colours and stops), then the border's, laid out
// across the whole rect, then its mode: 0 layered, 1 an image, 2 tiled; for an
// image, how far in it's sliced (px); and how much grain (0 to 1) goes over the
// fill. As with gradients, the fragment shader
// reads these from the buffer when it needs them, rather than having them all
// passed from the vertex shader.
struct Border {
    rect: vec4<f32>,
    params: vec4<f32>,
    clip: vec4<f32>,
    line: vec4<f32>,
    colors: array<u32, 8>,
    stops: array<vec4<f32>, 2>,
    border_line: vec4<f32>,
    border_colors: array<u32, 8>,
    border_stops: array<vec4<f32>, 2>,
    mode: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> borders: array<Border>;

struct BorderOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat, either) rect: vec4<f32>,
    @location(1) @interpolate(flat, either) params: vec4<f32>,
    // Which instance it is, in `borders`.
    @location(2) @interpolate(flat, either) instance: u32,
};

@vertex
fn vs_border(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32, inst: BorderInstance) -> BorderOut {
    var out: BorderOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.rect = inst.rect;
    out.params = inst.params;
    out.instance = ii;
    return out;
}

// A packed colour, premultiplied sRGB.
fn unpack(c: u32) -> vec4<f32> {
    let v = unpack4x8unorm(c);
    return vec4<f32>(v.rgb * v.a, v.a);
}

// The colour at `t` along a gradient whose stops are `stops`, as fill() blends
// them, from the segment it's in; a repeating `kind` repeats it (see
// repeated()). The segment's colours, packed, are then read and blended by
// fill_ramp() or border_ramp(), so only those two are read.
struct At {
    // The segment, and how far along it.
    i: u32,
    f: f32,
};

fn segment_at(along_t: f32, kind: f32, stops: array<vec4<f32>, 2>) -> At {
    let t = repeated(along_t, kind, stops[0].x, stops[1].w);
    let s = segment(t, stops[0], stops[1]);
    return At(s.i, between(t, s.a, s.b));
}

// The fill's gradient at `along_t`, premultiplied sRGB.
fn fill_ramp(i: u32, along_t: f32, kind: f32) -> vec4<f32> {
    let s = segment_at(along_t, kind, borders[i].stops);
    return mix(unpack(borders[i].colors[s.i]), unpack(borders[i].colors[s.i + 1u]), s.f);
}

// The border's gradient at `along_t`, premultiplied sRGB.
fn border_ramp(i: u32, along_t: f32, kind: f32) -> vec4<f32> {
    let s = segment_at(along_t, kind, borders[i].border_stops);
    return mix(unpack(borders[i].border_colors[s.i]), unpack(borders[i].border_colors[s.i + 1u]), s.f);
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
    let radius = min(corner_radius(in.params.x, local - half), min(half.x, half.y));
    let border = in.params.y;
    let d = sd_round_box(local - half, half, radius);
    // How much of the pixel is inside the rect, and inside its border.
    let coverage = clamp(0.5 - d * globals.aa, 0.0, 1.0);
    let inner = clamp(0.5 - (d + border) * globals.aa, 0.0, 1.0);

    // Tiled, both gradients are laid out across the padding box and repeat out
    // over the border; otherwise across the rect.
    let mode = borders[in.instance].mode.x;
    let tiled = mode > 1.5;
    var at = local;
    var across = size;
    if (tiled) {
        across = max(size - vec2<f32>(2.0 * border), vec2<f32>(1e-3));
        at = tile(local, across, border);
    }
    var fill: vec4<f32>;
    if (in.params.z > 0.5) {
        fill = fill_ramp(in.instance, along(at, across, in.params.z, borders[in.instance].line), in.params.z);
    } else {
        fill = unpack(borders[in.instance].colors[0]);
    }
    // Grain goes over the fill only, before the border's laid with it, so the
    // border stays clean. Premultiplied, so it's scaled by the fill's alpha.
    let grained = quad_grain(in.pos, in.rect, borders[in.instance].mode.w);
    if (grained != 0.0) {
        fill = vec4<f32>(clamp(fill.rgb + vec3<f32>(grained * fill.a), vec3<f32>(0.0), vec3<f32>(fill.a)), fill.a);
    }
    // The border's gradient, sampled once: where depends on the mode, as does
    // whether it's needed at all. `weight` scales it (an image's border band).
    var p = at;
    var needed = d + border > -1.0;
    var weight = 1.0;
    if (!tiled && mode < 0.5) {
        // Layered, it's needed under a fill it shows through, too.
        needed = needed || fill.a < 1.0;
    } else if (!tiled) {
        // An image: the border is square whatever the radius, and lies over the
        // fill, which keeps it.
        let square = sd_round_box(local - half, half, 0.0);
        let band = clamp(0.5 - square, 0.0, 1.0) * (1.0 - clamp(0.5 - (square + border), 0.0, 1.0));
        let slice = borders[in.instance].mode.yz;
        let x = sliced(local.x, size.x, border, slice.x);
        let y = sliced(local.y, size.y, border, slice.y);
        p = vec2<f32>(x.x, y.x);
        needed = band > 0.0;
        weight = band * x.y * y.y;
    }
    var g = vec4<f32>(0.0);
    if (needed) {
        g = border_ramp(in.instance, along(p, across, in.params.w, borders[in.instance].border_line), in.params.w);
    }

    var c = vec4<f32>(0.0);
    if (tiled) {
        // A background under a solid border, as CSS draws one: the border's
        // gradient is the fill's with the border's colour over it.
        let top = fill * inner;
        c = (top + g * (1.0 - inner)) * coverage;
    } else if (mode < 0.5) {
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
