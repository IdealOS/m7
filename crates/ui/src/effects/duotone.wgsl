// @name Duotone
// @category Color
// @tier composite
// @param shadows color #1b1446 1 "Shadows"
// @param highlights color #ffb35c 1 "Highlights"
// @param amount f32 0 1 0.01 1 "Amount"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let rgb = unpremul(c);
  // Placed between the two colours by perceived lightness (sRGB luma).
  let d = mix(P.shadows.rgb, P.highlights.rgb, luma(toSrgb(rgb)));
  return vec4f(mix(rgb, d, P.amount) * c.a, c.a);
}
