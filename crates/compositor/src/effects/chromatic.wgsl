// @name Chromatic aberration
// @category Stylize
// @tier composite
// @description Splits red and blue channels, either sideways or radially from the center.
// @param amount f32 0 24 0.1 3 "Amount (px)"
// @param radial bool 1 "Radial"
fn effect(uv: vec2f) -> vec4f {
  var dir = vec2f(1.0, 0.0);
  if (P.radial > 0.5) { dir = (uv - 0.5) * 2.0; }
  let o = cssToUV(dir * P.amount);
  let r = src(uv + o);
  let g = src(uv);
  let b = src(uv - o);
  return vec4f(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
}
