// @name Magnifier lens
// @category Motion
// @tier composite
// @description A round magnifier that follows the pointer.
// @param radius f32 20 300 1 90 "Radius (px)"
// @param zoom f32 1 5 0.01 2 "Zoom"
// @param ring f32 0 1 0.01 0.5 "Ring"
fn effect(uv: vec2f) -> vec4f {
  let m = lab.mouse.xy;
  let p = uvToCss(uv - m);
  let r = length(p);
  if (r > P.radius) { return src(uv); }
  let k = r / P.radius;
  let z = mix(P.zoom, 1.0, k * k * k);
  let c = src(m + cssToUV(p / z));
  let ring = smoothstep(P.radius - 3.0, P.radius - 1.0, r) * P.ring;
  return mix(c, vec4f(1.0), ring);
}
