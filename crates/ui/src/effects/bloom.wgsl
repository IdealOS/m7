// @name Bloom
// @category Lighting
// @tier layer
// @description Bright areas bleed light into their surroundings.
// @param threshold f32 0 1 0.01 0.65 "Threshold"
// @param intensity f32 0 3 0.01 1 "Intensity"
// @param radius f32 1 40 0.5 14 "Radius (px)"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let b = blurSrc(uv, P.radius);
  let bright = max(b.rgb - vec3f(P.threshold), vec3f(0.0)) / max(1.0 - P.threshold, 0.001);
  let add = bright * P.intensity;
  return vec4f(c.rgb + add, clamp(c.a + luma(add), 0.0, 1.0));
}
