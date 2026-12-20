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

// ---- blur -----------------------------------------------------------------
// A Gaussian (sigma about 0.41 of the radius) over the source or the backdrop.
// When an effect blurs with one `P.` param as the radius, as every built-in one
// does, the runner blurs the picture ahead of the effect at reduced size and keeps
// it (blur.wgsl), and blurSrc and blurBg read it once: `FAST_BLUR_SRC` and
// `FAST_BLUR_BG`, which the runner puts before the prelude. Otherwise they take the
// 64-tap golden-angle disk below, 64 reads a pixel: too slow for a Pi at window size.
@group(3) @binding(2) var blur_src: texture_2d<f32>;
@group(3) @binding(3) var blur_bg: texture_2d<f32>;
// Target uv to each blurred picture's uv: (uv - xy) * zw.
struct BlurMap { src: vec4f, bg: vec4f };
@group(3) @binding(4) var<uniform> blurMap: BlurMap;

// The disk's taps, worked out once: x, y in units of the radius, and the weight
// (exp(-2 r^2), normalized). shader.rs's tests check them against the formula.
const DISK = array<vec3f, 64>(
  vec3f(0.032030, 0.082381, 0.0355823), vec3f(-0.137291, -0.067739, 0.0344876),
  vec3f(0.189765, -0.055242, 0.0334265), vec3f(-0.121412, 0.199867, 0.0323981),
  vec3f(-0.051573, -0.260101, 0.0314013), vec3f(0.236281, 0.173519, 0.0304352),
  vec3f(-0.316825, 0.034416, 0.0294988), vec3f(0.225973, -0.257145, 0.0285912),
  vec3f(0.007530, 0.364357, 0.0277115), vec3f(-0.266065, -0.278652, 0.0268589),
  vec3f(0.404141, 0.027066, 0.0260326), vec3f(-0.331003, 0.264811, 0.0252316),
  vec3f(0.067969, -0.436684, 0.0244553), vec3f(0.254463, 0.382343, 0.0237029),
  vec3f(-0.462122, -0.114043, 0.0229737), vec3f(0.431956, -0.235800, 0.0222668),
  vec3f(-0.164286, 0.480440, 0.0215818), vec3f(-0.209466, -0.479126, 0.0209178),
  vec3f(0.491569, 0.217768, 0.0202742), vec3f(-0.523158, 0.176048, 0.0196504),
  vec3f(0.273598, -0.495436, 0.0190458), vec3f(0.136122, 0.563390, 0.0184599),
  vec3f(-0.491994, -0.330914, 0.0178919), vec3f(0.599198, -0.090273, 0.0173414),
  vec3f(-0.388870, 0.481241, 0.0168079), vec3f(-0.039107, -0.630006, 0.0162908),
  vec3f(0.463224, 0.446639, 0.0157896), vec3f(-0.655292, -0.016742, 0.0153038),
  vec3f(0.503411, -0.438052, 0.0148329), vec3f(-0.076610, 0.674588, 0.0143766),
  vec3f(-0.405897, -0.558399, 0.0139342), vec3f(0.687490, 0.139804, 0.0135055),
  vec3f(-0.610841, 0.366996, 0.0130900), vec3f(0.205604, -0.693660, 0.0126873),
  vec3f(0.321650, 0.660003, 0.0122969), vec3f(-0.692828, -0.273270, 0.0119186),
  vec3f(0.705189, -0.270225, 0.0115519), vec3f(-0.342041, 0.684796, 0.0111965),
  vec3f(-0.213149, -0.745741, 0.0108520), vec3f(0.669439, 0.411144, 0.0105181),
  vec3f(-0.781050, 0.150909, 0.0101945), vec3f(0.479800, -0.646707, 0.0098808),
  vec3f(0.084049, 0.810554, 0.0095768), vec3f(-0.616626, -0.547230, 0.0092822),
  vec3f(0.833750, -0.013163, 0.0089966), vec3f(-0.612660, 0.579297, 0.0087198),
  vec3f(0.061107, -0.850193, 0.0084515), vec3f(0.534899, 0.675330, 0.0081915),
  vec3f(-0.859504, -0.138079, 0.0079395), vec3f(0.734499, -0.483682, 0.0076952),
  vec3f(-0.217034, 0.861370, 0.0074585), vec3f(-0.425969, -0.789454, 0.0072290),
  vec3f(0.855552, 0.297225, 0.0070066), vec3f(-0.839513, 0.362153, 0.0067910),
  vec3f(0.377883, -0.841883, 0.0065821), vec3f(0.292694, 0.884035, 0.0063796),
  vec3f(-0.820272, -0.458221, 0.0061833), vec3f(0.922423, -0.218112, 0.0059930),
  vec3f(-0.537447, 0.790704, 0.0058087), vec3f(-0.138989, -0.954133, 0.0056299),
  vec3f(0.753245, 0.614764, 0.0054567), vec3f(-0.978676, 0.055959, 0.0052888),
  vec3f(0.689383, -0.708035, 0.0051261), vec3f(-0.030298, 0.995625, 0.0049684)
);
fn blurTex(t: texture_2d<f32>, uv: vec2f, r: vec2f) -> vec4f {
  if (max(r.x, r.y) <= 0.0) { return premul(textureSampleLevel(t, samp, uv, 0.0)); }
  var acc = vec4f(0.0);
  for (var i = 0u; i < 64u; i++) {
    let k = DISK[i];
    acc += premul(textureSampleLevel(t, samp, uv + k.xy * r, 0.0)) * k.z;
  }
  return acc;
}
// The same disk over the source, through src, so the padding blurs in clear.
fn blurSrcDisk(uv: vec2f, r: vec2f) -> vec4f {
  var acc = vec4f(0.0);
  for (var i = 0u; i < 64u; i++) {
    let k = DISK[i];
    acc += src(uv + k.xy * r) * k.z;
  }
  return acc;
}
fn blurSrc(uv: vec2f, radiusCss: f32) -> vec4f {
  if (radiusCss <= 0.0) { return src(uv); }
  if (FAST_BLUR_SRC) { return textureSampleLevel(blur_src, backdrop_samp, (uv - blurMap.src.xy) * blurMap.src.zw, 0.0); }
  return blurSrcDisk(uv, cssToUV(vec2f(radiusCss)));
}
fn blurBg(suv: vec2f, radiusCss: f32) -> vec4f {
  // (Each path returns without the disk, so an effect made ahead has no loop.)
  if (FAST_BLUR_BG) {
    if (radiusCss <= 0.0) { return bgScreen(suv); }
    return textureSampleLevel(blur_bg, backdrop_samp, (suv - blurMap.bg.xy) * blurMap.bg.zw, 0.0);
  }
  return blurTex(backdrop, suv, vec2f(radiusCss) * displayScale() / screenRes());
}

// The image pipeline draws the result, and it takes straight alpha.
@fragment
fn fs(in: VOut) -> @location(0) vec4f {
  let c = effect(in.uv);
  return vec4f(c.rgb / max(c.a, 1e-4), clamp(c.a, 0.0, 1.0));
}
