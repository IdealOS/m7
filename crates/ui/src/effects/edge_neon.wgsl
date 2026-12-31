// @name Edge neon
// @category Stylize
// @tier composite
// @description Sobel edge detection drawn as glowing lines.
// @param strength f32 0 3 0.01 1.2 "Strength"
// @param darken f32 0 1 0.01 0.6 "Darken base"
// @param color color #4df3ff 1 "Color"
// Edges found in sRGB lightness, which is closer to what the eye sees as an edge.
fn lum(c: vec4f) -> f32 { return luma(toSrgb(unpremul(c))); }
fn effect(uv: vec2f) -> vec4f {
  let e = cssToUV(vec2f(1.0));
  let tl = lum(src(uv + vec2f(-e.x, -e.y)));
  let tc = lum(src(uv + vec2f(0.0, -e.y)));
  let tr = lum(src(uv + vec2f(e.x, -e.y)));
  let ml = lum(src(uv + vec2f(-e.x, 0.0)));
  let mr = lum(src(uv + vec2f(e.x, 0.0)));
  let bl = lum(src(uv + vec2f(-e.x, e.y)));
  let bc = lum(src(uv + vec2f(0.0, e.y)));
  let br = lum(src(uv + vec2f(e.x, e.y)));
  let gx = -tl - 2.0 * ml - bl + tr + 2.0 * mr + br;
  let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
  let g = length(vec2f(gx, gy));
  let c = src(uv);
  let neon = P.color.rgb * smoothstep(0.05, 0.5, g) * P.strength;
  return vec4f(c.rgb * (1.0 - P.darken) + neon * c.a, c.a);
}
