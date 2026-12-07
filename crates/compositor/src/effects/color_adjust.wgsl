// @name Color adjust
// @category Color
// @tier composite
// @description Brightness, contrast, saturation and hue. Handy for an inactive-window look.
// @param brightness f32 -1 1 0.01 0 "Brightness"
// @param contrast f32 0 2 0.01 1 "Contrast"
// @param saturation f32 0 2 0.01 1 "Saturation"
// @param hue f32 -180 180 1 0 "Hue shift (deg)"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  // Graded in sRGB, as CSS filters are.
  var rgb = toSrgb(unpremul(c));
  rgb = hueRotate(rgb, radians(P.hue));
  rgb = mix(vec3f(luma(rgb)), rgb, P.saturation);
  rgb = (rgb - 0.5) * P.contrast + 0.5 + P.brightness;
  return vec4f(toLinear(clamp(rgb, vec3f(0.0), vec3f(1.0))) * c.a, c.a);
}
