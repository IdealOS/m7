// What a gradient is at a pixel, shared by the quad shader (quad.wgsl) and
// text's paints (paint.wgsl): the renderer puts this file before each. A
// gradient has a kind (render.rs's KIND_*, see shape_of()), a `line` that lays
// it out across a rect, and up to sixteen stops in order; the colour at a
// pixel blends the two stops either side of it, premultiplied sRGB, as CSS
// does. Functions that take `full` take it as a constant: quad.wgsl's fs_main
// passes false, which leaves out conic and sixteen-stop code (see fs_full).

// How far along a gradient of `kind` (see shape_of()) with `line`
// (as GradientInstance's) a pixel `local` from the top left of a rect `size`
// across is: 0 at its start, 1 at its end. Only a `full` shader has conic
// gradients (see fs_full).
fn along(local: vec2<f32>, size: vec2<f32>, kind: f32, line: vec4<f32>, full: bool) -> f32 {
    let shape = shape_of(kind, full);
    if (full && shape > 2.5) {
        // Conic: how far round the turn from where it starts, clockwise (y is
        // down, so straight up is -y), 0 to 1.
        let d = local - line.xy;
        return fract((atan2(d.x, -d.y) - line.z) / 6.28318530718);
    }
    if (shape > 1.5) {
        // Radial: which ring it's on, 1 at the radii. A radius of 0 is, as in
        // CSS, a ring too small to see, so all of it is past the last stop.
        return length((local - line.xy) / max(line.zw, vec2<f32>(1e-6)));
    }
    if (line.z > 0.0) {
        return dot(local - size * 0.5, line.xy) / line.z + 0.5;
    }
    return 0.0;
}

// What a gradient's kind is (KIND_* in render.rs): 1 linear, 2 radial, plus 2
// for a repeating one, as fs_main takes them; then, only in a `full` shader
// (fs_full), 5 conic and 7 repeating conic, and 16 more for any with more
// than eight stops, which reads all sixteen (see few_segment()). With `full`
// a constant false, these come down to fs_main's own few instructions.
fn stripped(kind: f32, full: bool) -> f32 {
    return select(kind, kind - 16.0, full && kind > 15.5);
}

fn many(kind: f32) -> bool {
    return kind > 15.5;
}

// A kind's shape, without its repeating or its many stops: 1 linear, 2 radial,
// 3 conic.
fn shape_of(kind: f32, full: bool) -> f32 {
    let k = stripped(kind, full);
    if (full && k > 4.5) {
        return 3.0;
    }
    return select(k, k - 2.0, k > 2.5);
}

// `t` along a gradient of `kind` whose stops run from `first` to `last`: for a
// repeating one, brought within that run, as it tiles the line; otherwise as is.
// A run of no length doesn't repeat.
fn repeated(t: f32, kind: f32, first: f32, last: f32, full: bool) -> f32 {
    let run = last - first;
    let k = stripped(kind, full);
    let repeating = select(k > 2.5, k > 5.5, full && k > 4.5);
    if (!repeating || run <= 1e-6) {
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

// Which of a gradient's segments `t` is in: the last stop from the second on
// that it's past, or else the first segment; its index, and the stops either
// end. Stops past the last repeat it, so they're never past. Only that
// segment's two colours are then blended, so a pixel costs one blend and one
// division; the colour is exactly the one blending every segment in turn and
// keeping the last it's past would give.
//
// A gradient of eight stops or fewer reads only the first two vec4s of stops
// and compares them in turn (few_segment()). One of more (fs_full only) reads
// all four at once and, as they're in order, counts how many of the second to
// the fifteenth `t` is past with vector compares (past()). On the Pi's GPU a
// big gradient's pixels are bound by what they read: all sixteen stops made
// one a fifth slower, and finding the segment by halves, each read waiting on
// the one before, a quarter. The ones for 16 stops come once for each list of
// stops, as a function can't take a storage array.
struct Segment {
    i: u32,
    a: f32,
    b: f32,
};

// Which of the first seven segments `t` is in, for a gradient of eight stops
// or fewer, `sa` and `sb` its stops (the rest repeat the eighth): only those
// two vec4s are read. Most gradients have a few stops, and on the Pi's GPU a
// big gradient's pixels cost about as much again for each further vec4 read.
fn few_segment(t: f32, sa: vec4<f32>, sb: vec4<f32>) -> Segment {
    var s = Segment(0u, sa.x, sa.y);
    if (t > sa.y) { s = Segment(1u, sa.y, sa.z); }
    if (t > sa.z) { s = Segment(2u, sa.z, sa.w); }
    if (t > sa.w) { s = Segment(3u, sa.w, sb.x); }
    if (t > sb.x) { s = Segment(4u, sb.x, sb.y); }
    if (t > sb.y) { s = Segment(5u, sb.y, sb.z); }
    if (t > sb.z) { s = Segment(6u, sb.z, sb.w); }
    return s;
}

// How many of `stops`' second to fifteenth `t` is past: the segment it's in.
fn past(t: f32, stops: array<vec4<f32>, 4>) -> u32 {
    let one = vec4<f32>(1.0);
    let zero = vec4<f32>(0.0);
    let v = vec4<f32>(t);
    let n = dot(select(zero, one, v > stops[0]), vec4<f32>(0.0, 1.0, 1.0, 1.0))
        + dot(select(zero, one, v > stops[1]), one)
        + dot(select(zero, one, v > stops[2]), one)
        + dot(select(zero, one, v > stops[3]), vec4<f32>(1.0, 1.0, 1.0, 0.0));
    return u32(n);
}

// sRGB to linear light, exactly. (The usual three-term polynomial is a few 8-bit
// steps out in dark colours, which shows next to the same colour drawn plain.)
fn to_linear(s: vec3<f32>) -> vec3<f32> {
    let c = clamp(s, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}
