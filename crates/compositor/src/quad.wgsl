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

// A gradient quad, as the vertex shader reads it: the first five of its
// twenty-six vec4s. The fragment shader reads the rest, its colours and stops, from the
// instance buffer (Gradient, below).
struct GradientInstance {
    @location(0) rect: vec4<f32>,         // x, y, w, h (physical px)
    @location(1) border_color: vec4<f32>, // linear rgba
    @location(2) params: vec4<f32>,       // radius, border width, blur, kind (KIND_* in render.rs)
    @location(3) clip: vec4<f32>,         // x, y, w, h (physical px)
    // Linear: direction x, y, length (px), unused. Radial: centre x, y from the
    // rect's top left, radii x, y (px). Conic: centre x, y, where its turn starts
    // (radians clockwise from straight up), unused.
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
    colors: array<vec4<f32>, 16>,
    stops: array<vec4<f32>, 4>,
    effects: vec4<f32>,
    // Each corner's radii (across, down; physical px): top left and top right,
    // then bottom right and bottom left. Read only where effects.y is 1.
    corners: array<vec4<f32>, 2>,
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
    return shade_outside(local, size, fill, border_color, params);
}

// shade() for a quad that's no inset shadow. Its own function for fs_main,
// whose gradients are never inset shadows: with inset_shadow()'s code, the
// Pi's GPU ran that shader on half the threads.
fn shade_outside(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, border_color: vec4<f32>, params: vec3<f32>) -> vec4<f32> {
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
    // Which instance it is, in `gradients`: the only value passed on. The Pi 4
    // loads every varying at the start of the fragment shader and keeps it in a
    // register throughout; with the rect, line and params passed too, fs_main had
    // too few left for four threads (#374). They're read from `gradients` instead,
    // as are the colours and stops, and only the two colours a pixel blends.
    @location(0) @interpolate(flat, either) instance: u32,
};

// What the gradient fragment shaders work from: the instance's rect, line and
// params, read from `gradients`.
struct GIn {
    pos: vec4<f32>,
    rect: vec4<f32>,
    line: vec4<f32>,
    params: vec4<f32>,
    instance: u32,
};

fn gin(v: VOut) -> GIn {
    return GIn(v.pos, gradients[v.instance].rect, gradients[v.instance].line, gradients[v.instance].params, v.instance);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32, inst: GradientInstance) -> VOut {
    var out: VOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.instance = ii;
    return out;
}

// Stop `k` of gradient quad `n`'s stops, and of border quad `n`'s fill and border.
fn gstop(n: u32, k: u32) -> f32 {
    return gradients[n].stops[k >> 2u][k & 3u];
}

fn fstop(n: u32, k: u32) -> f32 {
    return borders[n].stops[k >> 2u][k & 3u];
}

fn bstop(n: u32, k: u32) -> f32 {
    return borders[n].border_stops[k >> 2u][k & 3u];
}

fn gsegment(n: u32, t: f32, stops: array<vec4<f32>, 4>) -> Segment {
    let i = past(t, stops);
    return Segment(i, gstop(n, i), gstop(n, i + 1u));
}

fn fsegment(n: u32, t: f32, stops: array<vec4<f32>, 4>) -> Segment {
    let i = past(t, stops);
    return Segment(i, fstop(n, i), fstop(n, i + 1u));
}

fn bsegment(n: u32, t: f32, stops: array<vec4<f32>, 4>) -> Segment {
    let i = past(t, stops);
    return Segment(i, bstop(n, i), bstop(n, i + 1u));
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
fn fill(in: GIn, full: bool) -> vec4<f32> {
    var c: vec4<f32>;
    var dither = 0.0;
    if (in.params.w > 0.5) {
        let n = in.instance;
        // The first eight stops read before anything else, so the reads are
        // under way while along() works: on the Pi this order is a few percent
        // faster.
        let sa = gradients[n].stops[0];
        let sb = gradients[n].stops[1];
        let along_t = along(quad_pos(in.pos) - in.rect.xy, in.rect.zw, in.params.w, in.line, full);
        var t: f32;
        var s: Segment;
        if (full && many(in.params.w)) {
            let stops = array<vec4<f32>, 4>(sa, sb, gradients[n].stops[2], gradients[n].stops[3]);
            t = repeated(along_t, in.params.w, sa.x, stops[3].w, full);
            s = gsegment(n, t, stops);
        } else {
            t = repeated(along_t, in.params.w, sa.x, sb.w, full);
            s = few_segment(t, sa, sb);
        }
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

fn gradient_quad(in: GIn, full: bool) -> vec4<f32> {
    // A border's colour only where there's a border, which a gradient quad has
    // only while plain quads are off; or an inset shadow's middle.
    var border_color = vec4<f32>(0.0);
    if (in.params.y != 0.0) {
        border_color = gradients[in.instance].border_color;
    }
    let local = quad_pos(in.pos) - in.rect.xy;
    // Corners of their own (elliptical, or not all alike): only the full
    // shader has this code, as `full` is a constant in each.
    // Or a border in dashes or dots: one more, or two. `full` comes first, and
    // effects is read again inside: read once before the test, fs_main (full
    // a constant false) kept that read and its register, and the Pi's GPU ran
    // it on two threads, not four.
    if (full && gradients[in.instance].effects.y >= 1.0) {
        let exact = gradients[in.instance].effects.y;
        let c = gradients[in.instance].corners;
        if (exact > 1.5) {
            return shade_dashed(local, in.rect.zw, fill(in, full), border_color, in.params.y, c[0], c[1], exact - 1.0, true);
        }
        return shade_exact(local, in.rect.zw, fill(in, full), border_color, in.params.yz, c[0], c[1]);
    }
    // An inset shadow only in the full shader (see shade_outside()).
    if (!full) {
        return shade_outside(local, in.rect.zw, fill(in, full), border_color, in.params.xyz);
    }
    return shade(local, in.rect.zw, fill(in, full), border_color, in.params.xyz);
}

// The radii (across, down) of the corner nearest `p` (from the rect's centre):
// `top` holds the top left's and top right's, `bottom` the bottom right's and
// bottom left's.
fn exact_radii(p: vec2<f32>, top: vec4<f32>, bottom: vec4<f32>) -> vec2<f32> {
    if (p.y < 0.0) {
        return select(top.zw, top.xy, p.x < 0.0);
    }
    return select(bottom.xy, bottom.zw, p.x < 0.0);
}

// The distance from `p` (from the centre) to the edge of a box `half` its size
// either way, its corner there elliptical, radii `r`: negative inside. In the
// corner's quarter, the distance to its ellipse, estimated as its value over
// its gradient (exact on a circle, close on a gentle ellipse); elsewhere, to
// the box's sides. A radius of 0 either way is a square corner.
fn sd_exact(p: vec2<f32>, half: vec2<f32>, r: vec2<f32>) -> f32 {
    let r2 = min(max(r, vec2<f32>(0.0)), half);
    let q = abs(p) - half + r2;
    if (q.x > 0.0 && q.y > 0.0 && r2.x > 0.0 && r2.y > 0.0) {
        let k0 = length(q / r2);
        let k1 = length(q / (r2 * r2));
        return k0 * (k0 - 1.0) / k1;
    }
    let d = abs(p) - half;
    return max(d.x, d.y);
}

// A quarter of the ellipse with radii `r`'s length (Ramanujan's estimate,
// exact for a circle).
fn quarter(r: vec2<f32>) -> f32 {
    return 0.25 * 3.14159265 * (3.0 * (r.x + r.y) - sqrt((3.0 * r.x + r.y) * (r.x + 3.0 * r.y)));
}

// How far along a border's middle `p` (from the centre) is: the middle is a box
// `hm` from the centre either way, its corners' radii `tl`, `tr`, `br`, `bl`, and
// it's measured clockwise from the end of the top-left corner, where
// simplehtml's CPU painter starts the line it dashes. A pixel past a corner is
// where its angle falls along the arc (exact on a circle).
fn along_border(p: vec2<f32>, hm: vec2<f32>, tl: vec2<f32>, tr: vec2<f32>, br: vec2<f32>, bl: vec2<f32>) -> f32 {
    let quarter_turn = 1.5707963;
    let top = 2.0 * hm.x - tl.x - tr.x;
    let to_right = top + quarter(tr);
    let right = to_right + 2.0 * hm.y - tr.y - br.y;
    let to_bottom = right + quarter(br);
    let bottom = to_bottom + 2.0 * hm.x - br.x - bl.x;
    let to_left = bottom + quarter(bl);
    let left = to_left + 2.0 * hm.y - bl.y - tl.y;
    // The corner of the quarter `p` is in, by its signs `s`: its radii, where
    // its arc starts along the middle, its centre. Each corner's arc lies
    // within its own quarter (its radii are at most `hm`), so only this one
    // can hold `p`, and one atan2 does: the same to the bit as trying each
    // corner in turn, as its arguments are the same up to their signs.
    let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), p > vec2<f32>(0.0));
    let right_side = s.x > 0.0;
    let r = select(select(tl, bl, s.y > 0.0), select(tr, br, s.y > 0.0), right_side);
    let start = select(select(left, bottom, s.y > 0.0), select(top, right, s.y > 0.0), right_side);
    let c = s * (hm - r);
    if (s.x * (p.x - c.x) > 0.0 && s.y * (p.y - c.y) > 0.0 && r.x > 0.0 && r.y > 0.0) {
        // Clockwise from where its arc starts: the quarter turned to the top
        // right's, as the top right's and bottom left's are mirror images of
        // the others across a diagonal.
        let w = s * (p - c) / r;
        let swap = s.x * s.y > 0.0;
        let a = select(w.x, w.y, swap);
        let b = select(w.y, w.x, swap);
        return start + atan2(a, b) / quarter_turn * quarter(r);
    }
    // On a side: the nearer one.
    let d = abs(p) - hm;
    if (d.y > d.x) {
        if (p.y < 0.0) {
            return p.x - (tl.x - hm.x);
        }
        return to_bottom + (hm.x - br.x) - p.x;
    }
    if (p.x > 0.0) {
        return to_right + p.y - (tr.y - hm.y);
    }
    return to_left + (hm.y - bl.y) - p.y;
}

// along_border() with square corners, the same to the bit, without the
// corners' code: the compiler can't drop that by itself, as it can't tell
// middle_radii() makes no corner of a radius of 0.
fn along_square(p: vec2<f32>, hm: vec2<f32>) -> f32 {
    let top = 2.0 * hm.x;
    let right = top + 2.0 * hm.y;
    let bottom = right + 2.0 * hm.x;
    let d = abs(p) - hm;
    if (d.y > d.x) {
        if (p.y < 0.0) {
            return p.x + hm.x;
        }
        return right + hm.x - p.x;
    }
    if (p.x > 0.0) {
        return top + p.y + hm.y;
    }
    return bottom + hm.y - p.y;
}

// A corner's radii along a border's middle, `w` in from its edge: each in by
// half the width, a corner square if either comes to nothing, at most `hm`.
fn middle_radii(r: vec2<f32>, w: f32, hm: vec2<f32>) -> vec2<f32> {
    let m = r - vec2<f32>(w * 0.5);
    if (m.x <= 0.0 || m.y <= 0.0) {
        return vec2<f32>(0.0);
    }
    return min(m, hm);
}

// How much of a border's colour shows at `p` for a border `w` wide in dashes
// (`style` 1: three widths long, gaps as long, square ends) or dots (2: a width
// across, two widths apart), `d` from its outer edge (negative inside). As
// simplehtml's CPU painter strokes them, along the border's middle.
fn dashed(p: vec2<f32>, half: vec2<f32>, top: vec4<f32>, bottom: vec4<f32>, w: f32, style: f32, d: f32, curved: bool) -> f32 {
    let hm = max(half - vec2<f32>(w * 0.5), vec2<f32>(0.0));
    var t = along_square(p, hm);
    if (curved) {
        t = along_border(
            p,
            hm,
            middle_radii(top.xy, w, hm),
            middle_radii(top.zw, w, hm),
            middle_radii(bottom.xy, w, hm),
            middle_radii(bottom.zw, w, hm),
        );
    }
    if (style < 1.5) {
        let period = 6.0 * w;
        let m = t - floor(t / period) * period;
        return clamp(0.5 + min(m, 3.0 * w - m) * globals.aa, 0.0, 1.0);
    }
    let period = 2.0 * w;
    let along = t - round(t / period) * period;
    let across = d + w * 0.5;
    return clamp(0.5 - (length(vec2<f32>(along, across)) - w * 0.5) * globals.aa, 0.0, 1.0);
}

// How much of a bar's pixel at `local` (from its top left) is drawn: a side's
// border on its own, `size` the bar's, in dashes (style 1) or dots (2) along
// its longer side, from its start, as simplehtml's CPU painter draws one: its
// width `w` the shorter side, dashes 3w long every 6w, the last cut by the
// bar's end; dots w across, every 2w, while they fit.
fn bar(local: vec2<f32>, size: vec2<f32>, style: f32) -> f32 {
    let across = size.x >= size.y;
    let w = select(size.x, size.y, across);
    let long = select(size.y, size.x, across);
    let t = select(local.y, local.x, across);
    let off = select(local.x, local.y, across) - w * 0.5;
    if (style < 1.5) {
        let period = 6.0 * w;
        let m = t - floor(t / period) * period;
        // Within the dash, the bar's ends and its width (the quad is drawn
        // a pixel wider all round, for its edge's anti-aliasing).
        let inside = min(min(m, 3.0 * w - m), min(min(t, long - t), w * 0.5 - abs(off)));
        return clamp(0.5 + inside * globals.aa, 0.0, 1.0);
    }
    let last = max(floor((long - w) / (2.0 * w)), 0.0);
    let k = clamp(round((t - w * 0.5) / (2.0 * w)), 0.0, last);
    let d = length(vec2<f32>(t - (2.0 * k + 0.5) * w, off));
    return clamp(0.5 - (d - w * 0.5) * globals.aa, 0.0, 1.0);
}

// shade()'s fill, border and edge, and its outer shadow, for a quad whose
// corners each have their own radii (`top`, `bottom`: see exact_radii).
// `params` is the border's width and the blur.
fn shade_exact(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, border_color: vec4<f32>, params: vec2<f32>, top: vec4<f32>, bottom: vec4<f32>) -> vec4<f32> {
    let half = size * 0.5;
    let p = local - half;
    let r = exact_radii(p, top, bottom);
    let blur = params.y;
    if (blur > 0.0) {
        let inner = max(half - vec2<f32>(blur), vec2<f32>(0.0));
        let d = sd_exact(p, inner, r);
        return vec4<f32>(fill.rgb, fill.a * (1.0 - smoothstep(-blur, blur, d)));
    }
    // Well inside, clear of every corner, its border and a pixel of
    // anti-aliasing, it's the fill, as shade()'s: most of a big box's pixels.
    let most = max(max(max(top.x, top.y), max(top.z, top.w)), max(max(bottom.x, bottom.y), max(bottom.z, bottom.w)));
    let inset = max(most, params.x) + 1.0 / globals.aa;
    if (all(abs(p) < half - vec2<f32>(inset))) {
        return fill;
    }
    let d = sd_exact(p, half, r) * globals.aa;
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    var color = fill;
    let border = params.x;
    if (border > 0.0) {
        let inner = clamp(0.5 - (d + border * globals.aa), 0.0, 1.0);
        color = mix(border_color, color, inner);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}

// shade_exact() for a border in dashes or dots (`style`, see dashed(): 1
// dashes, 2 dots), its width `w`, or a bar: a side's border on its own, no
// border of its own, its fill in dashes or dots (see bar()). Dashed borders
// have no shadow, so no blur. Its own function, and fs_dashed its own shader,
// as its code more than doubled fs_exact's and the Pi's GPU then ran that
// shader on half as many threads: every quad with corners of its own got
// slower, not only these.
//
// `curved`, a constant in each shader, is whether its corners may be round:
// without, the radii are 0 and the corners' code folds away, which leaves
// fs_dashed, for nearly every dashed border, small enough for the Pi's GPU to
// run on four threads; fs_dashed_round has the rest.
fn shade_dashed(local: vec2<f32>, size: vec2<f32>, fill: vec4<f32>, border_color: vec4<f32>, w: f32, corners_top: vec4<f32>, corners_bottom: vec4<f32>, style: f32, curved: bool) -> vec4<f32> {
    let top = select(vec4<f32>(0.0), corners_top, curved);
    let bottom = select(vec4<f32>(0.0), corners_bottom, curved);
    if (w <= 0.0) {
        return vec4<f32>(fill.rgb, fill.a * bar(local, size, style));
    }
    let half = size * 0.5;
    let p = local - half;
    let most = max(max(max(top.x, top.y), max(top.z, top.w)), max(max(bottom.x, bottom.y), max(bottom.z, bottom.w)));
    let inset = max(most, w) + 1.0 / globals.aa;
    if (all(abs(p) < half - vec2<f32>(inset))) {
        return fill;
    }
    let edge = sd_exact(p, half, exact_radii(p, top, bottom));
    let d = edge * globals.aa;
    let coverage = clamp(0.5 - d, 0.0, 1.0);
    let inner = clamp(0.5 - (d + w * globals.aa), 0.0, 1.0);
    // Only in its dashes or dots; between them, the fill.
    var shown = dashed(p, half, top, bottom, w, style, edge, curved);
    if (style < 1.5) {
        shown = shown * (1.0 - inner);
    }
    let color = mix(fill, border_color, shown);
    return vec4<f32>(color.rgb, color.a * coverage);
}

// Two shaders from the one source: fs_main for gradients of eight stops or
// fewer that aren't conic, nearly every one, and fs_full for the rest (render.rs
// picks, by kind: full_kind()). `full` is a constant in each, so fs_main has
// none of the conic or sixteen-stop code, and comes out as it did before them.
// Measured on the Pi, a big gradient's pixels cost about 8% more for that code
// even where they never ran it, and fs_main also reads its stops first, which
// let along() overlap the reads: another 6%.
@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    return gradient_quad(gin(v), false);
}

@fragment
fn fs_full(v: VOut) -> @location(0) vec4<f32> {
    return gradient_quad(gin(v), true);
}

// A quad with corners of their own and no gradient, nearly every one an HTML
// page has: shade_exact() and nothing else, so it isn't held to fs_full's
// threads (that shader's gradient code needs registers the Pi has few of).
@fragment
fn fs_exact(v: VOut) -> @location(0) vec4<f32> {
    let in = gin(v);
    let n = in.instance;
    var border_color = vec4<f32>(0.0);
    if (in.params.y != 0.0) {
        border_color = gradients[n].border_color;
    }
    let c = gradients[n].colors[0];
    var fill = vec4<f32>(0.0);
    if (c.a > 0.0) {
        fill = vec4<f32>(to_linear(c.rgb / c.a), c.a);
    }
    let corners = gradients[n].corners;
    let local = quad_pos(in.pos) - in.rect.xy;
    return shade_exact(local, in.rect.zw, fill, border_color, in.params.yz, corners[0], corners[1]);
}

// A quad with a border in dashes or dots and no gradient, or a bar (a side's
// border on its own): shade_dashed() and nothing else, its own shader so that
// fs_exact keeps its threads (see shade_dashed()); fs_dashed for square
// corners, fs_dashed_round for any round one.
@fragment
fn fs_dashed(v: VOut) -> @location(0) vec4<f32> {
    return dashed_quad(gin(v), false);
}

@fragment
fn fs_dashed_round(v: VOut) -> @location(0) vec4<f32> {
    return dashed_quad(gin(v), true);
}

fn dashed_quad(in: GIn, curved: bool) -> vec4<f32> {
    let n = in.instance;
    var border_color = vec4<f32>(0.0);
    if (in.params.y != 0.0) {
        border_color = gradients[n].border_color;
    }
    let c = gradients[n].colors[0];
    var fill = vec4<f32>(0.0);
    if (c.a > 0.0) {
        fill = vec4<f32>(to_linear(c.rgb / c.a), c.a);
    }
    let corners = gradients[n].corners;
    let local = quad_pos(in.pos) - in.rect.xy;
    return shade_dashed(local, in.rect.zw, fill, border_color, in.params.y, corners[0], corners[1], gradients[n].effects.y - 1.0, curved);
}

// --- A gradient border --------------------------------------------------------------
//
// The fill and the border's gradient in one pass, so the edge between them is one
// anti-aliased blend with nothing behind showing through. Colours come as sRGB
// bytes, four to a u32 (red lowest), not premultiplied: see BorderInstance.

struct BorderInstance {
    @location(0) rect: vec4<f32>,
    // Radius, border width, the fill's kind of gradient and the border's (0 none,
    // see shape_of()).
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
    colors: array<u32, 16>,
    stops: array<vec4<f32>, 4>,
    border_line: vec4<f32>,
    border_colors: array<u32, 16>,
    border_stops: array<vec4<f32>, 4>,
    mode: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> borders: array<Border>;

struct BorderOut {
    @builtin(position) pos: vec4<f32>,
    // Which instance it is, in `borders`: the only value passed on, as VOut's.
    @location(0) @interpolate(flat, either) instance: u32,
};

// What the border fragment shaders work from, as GIn: read from `borders`.
struct BIn {
    pos: vec4<f32>,
    rect: vec4<f32>,
    params: vec4<f32>,
    instance: u32,
};

@vertex
fn vs_border(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32, inst: BorderInstance) -> BorderOut {
    var out: BorderOut;
    out.pos = clip_position(corner(vi, inst.rect, inst.clip));
    out.instance = ii;
    return out;
}

// A packed colour, premultiplied sRGB.
fn unpack(c: u32) -> vec4<f32> {
    let v = unpack4x8unorm(c);
    return vec4<f32>(v.rgb * v.a, v.a);
}

// The fill's gradient at `along_t`, premultiplied sRGB, as fill() blends a
// gradient: a repeating `kind` repeated (see repeated()), then the two colours
// of the segment it's in, packed, read and blended.
fn fill_ramp(n: u32, along_t: f32, kind: f32, full: bool) -> vec4<f32> {
    var t: f32;
    var s: Segment;
    if (full && many(kind)) {
        let stops = borders[n].stops;
        t = repeated(along_t, kind, stops[0].x, stops[3].w, full);
        s = fsegment(n, t, stops);
    } else {
        let sa = borders[n].stops[0];
        let sb = borders[n].stops[1];
        t = repeated(along_t, kind, sa.x, sb.w, full);
        s = few_segment(t, sa, sb);
    }
    return mix(unpack(borders[n].colors[s.i]), unpack(borders[n].colors[s.i + 1u]), between(t, s.a, s.b));
}

// The border's gradient at `along_t`, premultiplied sRGB.
fn border_ramp(n: u32, along_t: f32, kind: f32, full: bool) -> vec4<f32> {
    var t: f32;
    var s: Segment;
    if (full && many(kind)) {
        let stops = borders[n].border_stops;
        t = repeated(along_t, kind, stops[0].x, stops[3].w, full);
        s = bsegment(n, t, stops);
    } else {
        let sa = borders[n].border_stops[0];
        let sb = borders[n].border_stops[1];
        t = repeated(along_t, kind, sa.x, sb.w, full);
        s = few_segment(t, sa, sb);
    }
    return mix(unpack(borders[n].border_colors[s.i]), unpack(borders[n].border_colors[s.i + 1u]), between(t, s.a, s.b));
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

// fs_border and fs_border_full, as fs_main and fs_full: fs_border_full for a
// quad whose fill or border is conic or has more than eight stops. Image borders
// have a shader of their own, fs_border_image: with that code in, fs_border ran
// only two threads on the Pi (#374).
@fragment
fn fs_border(v: BorderOut) -> @location(0) vec4<f32> {
    return border_quad(BIn(v.pos, borders[v.instance].rect, borders[v.instance].params, v.instance), false, false);
}

@fragment
fn fs_border_image(v: BorderOut) -> @location(0) vec4<f32> {
    return border_quad(BIn(v.pos, borders[v.instance].rect, borders[v.instance].params, v.instance), false, true);
}

@fragment
fn fs_border_full(v: BorderOut) -> @location(0) vec4<f32> {
    return border_quad(BIn(v.pos, borders[v.instance].rect, borders[v.instance].params, v.instance), true, false);
}

fn border_quad(in: BIn, full: bool, image: bool) -> vec4<f32> {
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
    // fs_border_image draws only image borders and fs_border never does (render.rs
    // picks, by mode), so each has only its own modes' code: `image` is a
    // constant in each. fs_border_full, for the rare conic or many-stop
    // gradients, draws every mode.
    let mode = borders[in.instance].mode.x;
    let tiled = !image && mode > 1.5;
    let layered = !image && mode < 0.5;
    let as_image = image || (full && !tiled && !layered);
    var at = local;
    var across = size;
    if (tiled) {
        across = max(size - vec2<f32>(2.0 * border), vec2<f32>(1e-3));
        at = tile(local, across, border);
    }
    var fill: vec4<f32>;
    if (in.params.z > 0.5) {
        fill = fill_ramp(in.instance, along(at, across, in.params.z, borders[in.instance].line, full), in.params.z, full);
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
    if (layered) {
        // Layered, it's needed under a fill it shows through, too.
        needed = needed || fill.a < 1.0;
    } else if (as_image) {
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
        g = border_ramp(in.instance, along(p, across, in.params.w, borders[in.instance].border_line, full), in.params.w, full);
    }

    var c = vec4<f32>(0.0);
    if (tiled) {
        // A background under a solid border, as CSS draws one: the border's
        // gradient is the fill's with the border's colour over it.
        let top = fill * inner;
        c = (top + g * (1.0 - inner)) * coverage;
    } else if (layered) {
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
