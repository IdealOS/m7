// @name Film grain
// @category Stylize
// @tier composite
// @param amount f32 0 0.4 0.001 0.07 "Amount"
// @param animated bool 1 "Animated"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let seed = select(0.0, fract(seconds() * 13.7) * 1000.0, P.animated > 0.5);
  let n = hash21(floor(uv * targetRes()) + seed) - 0.5;
  // Added in sRGB steps, so the grain is as visible in the shadows as in the highlights.
  let rgb = toLinear(toSrgb(unpremul(c)) + vec3f(n * P.amount));
  return vec4f(rgb * c.a, c.a);
}
