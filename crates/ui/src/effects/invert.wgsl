// @name Invert
// @category Color
// @tier composite
// @param amount f32 0 1 0.01 1 "Amount"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  // Inverted in sRGB, as CSS's invert() is: mid grey stays mid grey.
  let rgb = toSrgb(unpremul(c));
  return vec4f(toLinear(mix(rgb, 1.0 - rgb, P.amount)) * c.a, c.a);
}
