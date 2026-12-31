// @name Drop shadow
// @category Lighting
// @tier shape
// @description Analytic Gaussian shadow of the window rect, composited underneath. Put it after shape/glass effects.
// @param offset_x f32 -60 60 0.5 0 "Offset X (px)"
// @param offset_y f32 -60 60 0.5 16 "Offset Y (px)"
// @param blur f32 0 80 0.5 36 "Blur (px)"
// @param spread f32 -30 30 0.5 0 "Spread (px)"
// @param radius f32 0 60 0.5 12 "Corner radius (px)"
// @param opacity f32 0 1 0.01 0.45 "Opacity"
// @param color color #000000 1 "Color"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let off = cssToUV(vec2f(P.offset_x, P.offset_y));
  let d = contentSD(uv - off, P.radius) - P.spread;
  let sigma = max(P.blur * 0.5, 0.5);
  let a = (0.5 - 0.5 * erfApprox(d / (sigma * 1.41421356))) * P.opacity * P.color.a;
  let sh = vec4f(P.color.rgb * a, a);
  return c + sh * (1.0 - c.a);
}
