// @name Specular sheen
// @category Lighting
// @tier composite
// @description A soft band of light sweeping across the window surface.
// @param angle f32 -90 90 1 25 "Angle (deg)"
// @param width f32 0.02 0.6 0.01 0.12 "Band width"
// @param speed f32 0 2 0.01 0.25 "Speed"
// @param intensity f32 0 1 0.01 0.18 "Intensity"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let q = contentLocal(uv) - 0.5;
  let a = radians(P.angle);
  let pos = dot(q, vec2f(cos(a), sin(a)));
  let travel = fract(seconds() * P.speed) * 3.0 - 1.5;
  let band = exp(-pow((pos - travel) / max(P.width, 0.001), 2.0));
  let m = contentMask(uv, 0.0) * c.a;
  return vec4f(c.rgb + vec3f(band * P.intensity * m), c.a);
}
