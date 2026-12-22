// The buffered compositor's one draw (see buffered.rs): part of a layer's buffer
// onto the frame. One instance per layer; four vertices per instance as a strip.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    _pad: vec2<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Instance {
    @location(0) rect: vec4<f32>,   // where on the frame: x, y, w, h (physical px)
    @location(1) uv: vec4<f32>,     // which part of the buffer: x, y, w, h (0 to 1)
    @location(2) params: vec4<f32>, // opacity, unused...
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
};

// Where instance `inst`'s corner `vi` goes on the frame, in clip space.
fn place(vi: u32, inst: Instance) -> vec4<f32> {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let world = inst.rect.xy + corner * inst.rect.zw;
    let ndc = world / globals.viewport * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    var out: VOut;
    out.pos = place(vi, inst);
    out.uv = inst.uv.xy + corner * inst.uv.zw;
    out.opacity = inst.params.x;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // The buffer holds premultiplied colour, so opacity scales all four channels.
    return textureSample(tex, samp, in.uv) * in.opacity;
}

// The screen's colour matrix (see night.rs), by rows. Only the tinted entry points
// read it: an untinted frame's pipelines are the plain ones.
struct Tint {
    r: vec4<f32>,
    g: vec4<f32>,
    b: vec4<f32>,
};

@group(2) @binding(0) var<uniform> tint: Tint;

// Premultiplied linear `c` through the matrix. Linear, so the layers blended after
// come out as the blend tinted.
fn tinted(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(dot(tint.r.rgb, c.rgb), dot(tint.g.rgb, c.rgb), dot(tint.b.rgb, c.rgb), c.a);
}

@fragment
fn fs_main_tinted(in: VOut) -> @location(0) vec4<f32> {
    return tinted(textureSample(tex, samp, in.uv) * in.opacity);
}

// A buffer drawn scaled (a window animating), sampled linearly (see buffered.rs).
// Kept apart from the plain copy above, which the Pi's GPU runs over every pixel a
// frame redraws and which slows by about a tenth with this one's extra work.
struct VScaled {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
    // The part of the buffer, x0, y0, x1, y1, to keep samples in.
    @location(2) @interpolate(flat) bounds: vec4<f32>,
};

@vertex
fn vs_scaled(@builtin(vertex_index) vi: u32, inst: Instance) -> VScaled {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    var out: VScaled;
    out.pos = place(vi, inst);
    out.uv = inst.uv.xy + corner * inst.uv.zw;
    out.opacity = inst.params.x;
    out.bounds = vec4<f32>(inst.uv.xy, inst.uv.xy + inst.uv.zw);
    return out;
}

fn scaled(in: VScaled) -> vec4<f32> {
    // Half a texel inside its part, so nothing from beyond it (an old, bigger
    // layer) bleeds in at the edges.
    let half = 0.5 / vec2<f32>(textureDimensions(tex));
    let uv = clamp(in.uv, in.bounds.xy + half, in.bounds.zw - half);
    return textureSample(tex, samp, uv) * in.opacity;
}

@fragment
fn fs_scaled(in: VScaled) -> @location(0) vec4<f32> {
    return scaled(in);
}

@fragment
fn fs_scaled_tinted(in: VScaled) -> @location(0) vec4<f32> {
    return tinted(scaled(in));
}

// A buffer bent by the genie effect (a window pouring into its entry in the top
// bar, see winanim.rs): drawn as a grid of GRID x GRID quads, two triangles each,
// whose corners `genie` moves. The same sums as winanim::genie, in physical pixels.
const GRID: u32 = 16u;

struct GenieInstance {
    @location(0) rect: vec4<f32>,   // where the part would be unbent: x, y, w, h
    @location(1) uv: vec4<f32>,
    @location(2) params: vec4<f32>, // opacity, how far along (0 to 1)
    @location(3) frame: vec4<f32>,  // the window's frame
    @location(4) into: vec4<f32>,   // the entry it pours into
};

fn genie(f: vec4<f32>, d: vec4<f32>, t: f32, p: vec2<f32>) -> vec2<f32> {
    let squeeze = smoothstep(0.0, 0.45, t);
    let slide = smoothstep(0.2, 1.0, t);
    let lag = 0.6;
    let down = d.y + d.w * 0.5 > f.y + f.w * 0.5;
    let vy = (p.y - f.y) / max(f.w, 1e-3);
    let v = select(vy, 1.0 - vy, down);
    let s = clamp(slide * (1.0 + lag) - lag * v, 0.0, 1.0);
    let y = mix(p.y, d.y + vy * d.w, s);
    let near = select(d.y + d.w, d.y, down);
    let far = select(f.y + f.w, f.y, down);
    var span = far - near;
    if abs(span) < 1.0 {
        span = select(1.0, -1.0, down);
    }
    let k = smoothstep(0.0, 1.0, (y - near) / span);
    let left = mix(f.x, mix(d.x, f.x, k), squeeze);
    let right = mix(f.x + f.z, mix(d.x + d.z, f.x + f.z, k), squeeze);
    let u = (p.x - f.x) / max(f.z, 1e-3);
    return vec2<f32>(mix(left, right, u), y);
}

@vertex
fn vs_genie(@builtin(vertex_index) vi: u32, inst: GenieInstance) -> VScaled {
    // Quad `vi / 6`, row by row; its corners 0, 1, 2 and 2, 1, 3 (as a strip's).
    let quad = vi / 6u;
    var corners = array<u32, 6>(0u, 1u, 2u, 2u, 1u, 3u);
    let c = corners[vi % 6u];
    let cell = vec2<u32>(quad % GRID + (c & 1u), quad / GRID + (c >> 1u));
    let k = vec2<f32>(cell) / f32(GRID);
    let world = genie(inst.frame, inst.into, inst.params.y, inst.rect.xy + k * inst.rect.zw);
    let ndc = world / globals.viewport * 2.0 - 1.0;
    var out: VScaled;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = inst.uv.xy + k * inst.uv.zw;
    out.opacity = inst.params.x;
    out.bounds = vec4<f32>(inst.uv.xy, inst.uv.xy + inst.uv.zw);
    return out;
}
