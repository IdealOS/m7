// The prelude of every `shader` node's effect (see shader.rs), adapted from
// Shader Lab's (github.com/joshmarinacci/shader-lab, src/shaders/prelude.wgsl),
// so its effect files run here unchanged. The compositor puts a `Params` struct,
// made from the effect's `// @param` lines, before it and the effect after it.
//
// Every effect is one full-target pass, `fn effect(uv: vec2f) -> vec4f`, uv 0 to
// 1 across the node's own texture. Textures are rgba8unorm-srgb, so sampling
// gives linear light. Colours are premultiplied inside an effect: `src` and `bg`
// premultiply the pictures (decoded with straight alpha) as they read them, and
// `fs` takes the alpha back out for the image pipeline, which draws the result.

struct Globals {
  viewport: vec2f, // the target, physical px (the node's size)
  _pad: vec2f,
};
@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>; // the source picture
@group(1) @binding(1) var samp: sampler;
// What's beneath: the backdrop picture, stretched over the node.
@group(3) @binding(0) var backdrop: texture_2d<f32>;
@group(3) @binding(1) var backdrop_samp: sampler;

struct Layer {
  rect: vec4f,    // where the target goes: x, y, w, h (physical px): 0, 0 and its size
  uv: vec4f,      // target uv to source uv: offset xy, scale zw (the content rect's inverse)
  params: vec4f,  // x: opacity, y: progress (0..1), z: display scale, w: seconds
  content: vec4f, // the picture in target uv, inside the padding: min.xy, max.xy
};
@group(2) @binding(0) var<uniform> layer: Layer;
@group(2) @binding(1) var<uniform> P: Params;

// The pointer, as Shader Lab gives it. The wobble springs aren't run here: 0.
struct Lab {
  mouse: vec4f, // xy: pointer in target uv, z: 1 if pressed, w: seconds since the last click
  click: vec4f, // xy: the last click in target uv
  vel: vec4f,   // unused: 0
  wob0: vec4f,  // unused: 0
  wob1: vec4f,  // unused: 0
};
@group(2) @binding(2) var<uniform> lab: Lab;

struct VOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VOut;
  o.pos = vec4f(p[i], 0.0, 1.0);
  o.uv = vec2f(p[i].x * 0.5 + 0.5, 0.5 - p[i].y * 0.5);
  return o;
}

fn premul(c: vec4f) -> vec4f { return vec4f(c.rgb * c.a, c.a); }

// ---- inputs, by name -------------------------------------------------------
fn targetRes() -> vec2f { return layer.rect.zw; }      // physical px
fn screenRes() -> vec2f { return globals.viewport; }  // physical px
fn displayScale() -> f32 { return layer.params.z; }   // physical px per logical px
fn progress() -> f32 { return layer.params.y; }       // transition, eased, 0..1
fn seconds() -> f32 { return layer.params.w; }        // free-running: redraws every frame
fn fullFrame() -> bool { return all(layer.rect.zw >= globals.viewport - vec2f(0.5)); }

// ---- sampling --------------------------------------------------------------
// The source picture fills the content rect; outside it (the padding) is clear.
fn src(uv: vec2f) -> vec4f {
  let q = layer.uv.xy + uv * layer.uv.zw;
  if (any(q < vec2f(0.0)) || any(q > vec2f(1.0))) { return vec4f(0.0); }
  return premul(textureSampleLevel(tex, samp, q, 0.0));
}
fn toScreen(uv: vec2f) -> vec2f { return (layer.rect.xy + uv * layer.rect.zw) / globals.viewport; }
fn bgScreen(suv: vec2f) -> vec4f { return premul(textureSampleLevel(backdrop, samp, suv, 0.0)); }
fn bg(uv: vec2f) -> vec4f { return bgScreen(toScreen(uv)); }

// ---- units (logical px, which the lab calls css px) ---------------------------
fn cssToUV(v: vec2f) -> vec2f { return v * displayScale() / targetRes(); }
fn uvToCss(v: vec2f) -> vec2f { return v * targetRes() / displayScale(); }

// ---- window geometry -------------------------------------------------------
fn sdRoundBox(p: vec2f, b: vec2f, r: f32) -> f32 {
  let rr = clamp(r, 0.0, min(b.x, b.y));
  let q = abs(p) - b + rr;
  return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}
// Signed distance in logical px to the window rect with corner radius r (negative inside).
fn contentSD(uv: vec2f, r: f32) -> f32 {
  let c = (layer.content.xy + layer.content.zw) * 0.5;
  let h = (layer.content.zw - layer.content.xy) * 0.5;
  return sdRoundBox(uvToCss(uv - c), uvToCss(h), r);
}
fn contentMask(uv: vec2f, r: f32) -> f32 { return 1.0 - smoothstep(-0.5, 0.5, contentSD(uv, r)); }
// 0..1 across the window rect.
fn contentLocal(uv: vec2f) -> vec2f { return (uv - layer.content.xy) / (layer.content.zw - layer.content.xy); }

// ---- color -----------------------------------------------------------------
fn toLinear(c: vec3f) -> vec3f {
  let x = max(c, vec3f(0.0));
  return select(pow((x + 0.055) / 1.055, vec3f(2.4)), x / 12.92, x <= vec3f(0.04045));
}
fn toSrgb(c: vec3f) -> vec3f {
  let x = max(c, vec3f(0.0));
  return select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3f(0.0031308));
}
fn luma(c: vec3f) -> f32 { return dot(c, vec3f(0.2126, 0.7152, 0.0722)); }
fn unpremul(c: vec4f) -> vec3f { return c.rgb / max(c.a, 1e-4); }
fn hueRotate(c: vec3f, a: f32) -> vec3f {
  let k = vec3f(0.57735);
  let ca = cos(a);
  return c * ca + cross(k, c) * sin(a) + k * dot(k, c) * (1.0 - ca);
}

// ---- noise -----------------------------------------------------------------
fn hash21(p: vec2f) -> f32 {
  var p3 = fract(vec3f(p.x, p.y, p.x) * 0.1031);
  p3 = p3 + dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}
fn vnoise(p: vec2f) -> f32 {
  let i = floor(p);
  let f = fract(p);
  let u = f * f * (3.0 - 2.0 * f);
  let a = hash21(i);
  let b = hash21(i + vec2f(1.0, 0.0));
  let c = hash21(i + vec2f(0.0, 1.0));
  let d = hash21(i + vec2f(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}
fn fbm(p: vec2f) -> f32 {
  var v = 0.0;
  var a = 0.5;
  var q = p;
  for (var i = 0; i < 5; i++) {
    v += a * vnoise(q);
    q = q * 2.03 + vec2f(1.7, 9.2);
    a *= 0.5;
  }
  return v;
}
fn erfApprox(x: f32) -> f32 {
  let s = sign(x);
  let a = abs(x);
  let t = 1.0 / (1.0 + 0.3275911 * a);
  let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
  return s * y;
}

// ---- blur (single-pass golden-angle disk, 64 taps: too slow for a Pi at window size) --
fn blurTex(t: texture_2d<f32>, uv: vec2f, r: vec2f) -> vec4f {
  if (max(r.x, r.y) <= 0.0) { return premul(textureSampleLevel(t, samp, uv, 0.0)); }
  var acc = vec4f(0.0);
  var wsum = 0.0;
  for (var i = 0u; i < 64u; i++) {
    let fi = f32(i) + 0.5;
    let rr = sqrt(fi / 64.0);
    let a = fi * 2.39996323;
    let o = vec2f(cos(a), sin(a)) * rr;
    let w = exp(-rr * rr * 2.0);
    acc += premul(textureSampleLevel(t, samp, uv + o * r, 0.0)) * w;
    wsum += w;
  }
  return acc / wsum;
}
// The same disk over the source, through src, so the padding blurs in clear.
fn blurSrc(uv: vec2f, radiusCss: f32) -> vec4f {
  let r = cssToUV(vec2f(radiusCss));
  if (radiusCss <= 0.0) { return src(uv); }
  var acc = vec4f(0.0);
  var wsum = 0.0;
  for (var i = 0u; i < 64u; i++) {
    let fi = f32(i) + 0.5;
    let rr = sqrt(fi / 64.0);
    let a = fi * 2.39996323;
    let o = vec2f(cos(a), sin(a)) * rr;
    let w = exp(-rr * rr * 2.0);
    acc += src(uv + o * r) * w;
    wsum += w;
  }
  return acc / wsum;
}
fn blurBg(suv: vec2f, radiusCss: f32) -> vec4f { return blurTex(backdrop, suv, vec2f(radiusCss) * displayScale() / screenRes()); }

// The image pipeline draws the result, and it takes straight alpha.
@fragment
fn fs(in: VOut) -> @location(0) vec4f {
  let c = effect(in.uv);
  return vec4f(c.rgb / max(c.a, 1e-4), clamp(c.a, 0.0, 1.0));
}
