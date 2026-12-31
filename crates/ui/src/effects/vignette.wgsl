// @name Vignette
// @category Stylize
// @tier screen
// @param amount f32 0 1 0.01 0.6 "Amount"
// @param radius f32 0 1.2 0.01 0.55 "Radius"
// @param softness f32 0.01 1 0.01 0.45 "Softness"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let d = length((uv - 0.5) * vec2f(targetRes().x / targetRes().y, 1.0));
  let v = 1.0 - smoothstep(P.radius, P.radius + P.softness, d);
  return vec4f(c.rgb * mix(1.0, v, P.amount), c.a);
}
