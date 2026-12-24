// Noise shared by quad.wgsl and backdrop.wgsl, which the renderer puts before
// each of them (render.rs's `with_noise`): the dither's pattern, and grain.

// How many 8-bit sRGB steps, at most, grain of 1 moves a colour either way:
// backdrop.rs's `GRAIN_STEPS` (a test keeps the two the same). Grain's noise is
// triangular, so most pixels move far less.
const GRAIN_STEPS: f32 = 24.0;

// Interleaved gradient noise: a fixed pattern in [0, 1) by pixel, so a partial
// frame redraws the very same pixels a full one would. Fine for a dither of half
// a step; at grain's strength its lines would show.
fn noise(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// A PCG hash (Jarkko and Olano, "Hash Functions for GPU Rendering", 2020).
fn pcg(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

// Grain at pixel `p` (whole pixels, 0 or more): white noise, the sum of two
// uniform halves of one hash, so it's triangular in [-1, 1]: most pixels near
// the colour, few far off, like film.
fn grain(p: vec2<f32>) -> f32 {
    let q = vec2<u32>(max(floor(p), vec2<f32>(0.0)));
    let h = pcg(q.x + pcg(q.y));
    let a = f32(h & 0xffffu) / 65535.0;
    let b = f32(h >> 16u) / 65535.0;
    return a + b - 1.0;
}

// How far grain of `amount` (0 to 1) moves an sRGB channel at pixel `p`, in sRGB
// (0 to 1): up to GRAIN_STEPS of its 8-bit steps either way. sRGB's steps are
// about even to the eye, so it's as strong in light colours as dark, which the
// backdrop, blending in linear light, works out per corner instead
// (backdrop.rs's `grain_amp`).
fn grain_srgb(p: vec2<f32>, amount: f32) -> f32 {
    return grain(p) * amount * GRAIN_STEPS / 255.0;
}
