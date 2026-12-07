// @name Liquid glass
// @category Glass
// @tier backdrop
// @description Refracts the backdrop through a curved bezel along the window edge, with dispersion and a rim highlight.
// @param radius f32 0 80 0.5 26 "Corner radius (px)"
// @param bezel f32 1 80 0.5 22 "Bezel width (px)"
// @param refraction f32 -80 80 0.5 36 "Refraction (px)"
// @param dispersion f32 0 12 0.1 3 "Dispersion (px)"
// @param blur f32 0 20 0.25 1.5 "Backdrop blur (px)"
// @param highlight f32 0 1 0.01 0.45 "Rim highlight"
// @param content_opacity f32 0 1 0.01 0.25 "Content opacity"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let d = contentSD(uv, P.radius);
  let m = 1.0 - smoothstep(-0.5, 0.5, d);
  if (m <= 0.0) { return c; }
  let e = cssToUV(vec2f(1.0));
  let g = vec2f(
    contentSD(uv + vec2f(e.x, 0.0), P.radius) - contentSD(uv - vec2f(e.x, 0.0), P.radius),
    contentSD(uv + vec2f(0.0, e.y), P.radius) - contentSD(uv - vec2f(0.0, e.y), P.radius));
  let n = g / max(length(g), 1e-4);
  let t = clamp(1.0 + d / max(P.bezel, 1.0), 0.0, 1.0);
  let sres = screenRes();
  let suv = toScreen(uv) - n * (t * t * t * P.refraction) * displayScale() / sres;
  let disp = n * (P.dispersion * t * t) * displayScale() / sres;
  let col0 = vec3f(
    blurBg(suv - disp, P.blur).r,
    blurBg(suv, P.blur).g,
    blurBg(suv + disp, P.blur).b);
  let light = normalize(vec2f(-0.6, -0.8));
  let rim = pow(t, 4.0) * (0.3 + 0.7 * max(dot(n, light), 0.0)) * P.highlight;
  let col = col0 + vec3f(rim);
  let w = c * P.content_opacity;
  return mix(c, w + vec4f(col, 1.0) * (1.0 - w.a), m);
}
