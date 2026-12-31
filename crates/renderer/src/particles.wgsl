// Snow over the desktop (see background.rs). Stateless: every flake's place is a
// formula of the time and its instance number, so nothing is kept or uploaded but
// the time. Each flake is a small square (two triangles, six vertices) shaded as a
// soft white dot, premultiplied, over the backdrop. Which flake an instance draws
// comes from a buffer of flake numbers, so a frame redrawing a little of the screen
// draws only the flakes there: `background::flake_box` works out the same places on
// the CPU, and must be changed with this.
//
// Flakes have a depth, from far (small, faint, slow) to near (larger, brighter,
// faster), which gives the fall some parallax. Each drifts side to side on a sine
// of its own as it falls, and wraps round at the bottom and the sides.

struct Globals {
    viewport: vec2<f32>, // the frame, physical pixels
    origin: vec2<f32>,   // the target's corner on the frame: non-zero for an alias
};

@group(0) @binding(0) var<uniform> globals: Globals;

struct Snow {
    time: f32,  // seconds, already scaled by the speed
    scale: f32, // physical pixels per logical pixel
    _pad: vec2<f32>,
    color: vec4<f32>, // the flakes' colour, linear: white, but for the screen's tint
};

@group(1) @binding(0) var<uniform> snow: Snow;

// A hash of n in [0, 1): PCG's output function, good enough that neighbouring
// flakes look unrelated.
fn hash(n: u32) -> f32 {
    var x = n * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    x = (x >> 22u) ^ x;
    return f32(x >> 8u) / 16777216.0;
}

struct VOut {
    @builtin(position) pos: vec4<f32>,
    // Where in the flake, -1 to 1 across its radius (the square has a pixel's room
    // around the dot, for its soft edge).
    @location(0) local: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) radius: f32,
};

const CORNERS = array<vec2<f32>, 6>(
    vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, 1.0),
    vec2<f32>(-1.0, 1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
);

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @location(0) flake: u32) -> VOut {
    let seed = flake * 6u;
    let depth = hash(seed);
    let radius = mix(1.0, 3.6, depth * depth) * snow.scale;
    let fall = mix(16.0, 72.0, depth) * snow.scale;   // pixels a second
    let sway = mix(4.0, 26.0, depth) * snow.scale;    // pixels either side
    let freq = mix(0.25, 0.8, hash(seed + 1u));       // radians a second
    let phase = hash(seed + 2u) * 6.2831853;
    let size = globals.viewport;
    // In proportion to the scale, as everything here is: a flake is in the same
    // place on the screen at any scale (the background plane draws snow at half
    // size, #716, and background::Flake lands it where it's seen).
    let room = 2.0 * radius + 2.0 * snow.scale;
    let span = size + 2.0 * room;
    let y = fract(hash(seed + 3u) + snow.time * fall / span.y) * span.y - room;
    let drift = sin(snow.time * freq + phase) * sway;
    let x = fract(hash(seed + 4u) + drift / span.x) * span.x - room;

    let corner = CORNERS[vi];
    let half = radius + 1.0;
    let p = vec2<f32>(x, y) + corner * half;
    let ndc = p / size * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.local = corner * half;
    out.alpha = mix(0.3, 0.9, depth);
    out.radius = radius;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // Pixels from the dot's edge: inside is positive. A pixel-wide soft edge, plus
    // a glow over the outer half so the bigger flakes look soft, not cut out.
    let d = length(in.local);
    let edge = clamp(in.radius - d + 0.5, 0.0, 1.0);
    let glow = 1.0 - smoothstep(in.radius * 0.4, in.radius, d);
    let a = in.alpha * edge * mix(0.55, 1.0, glow);
    return snow.color * a;
}
