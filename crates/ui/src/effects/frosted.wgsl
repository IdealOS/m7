// @name Frosted glass
// @category Glass
// @tier backdrop
// @description Backdrop blur: the wallpaper behind the window shows through, blurred and tinted. Uses the window's alpha as the glass shape, so put it after Rounded corners and before Drop shadow.
// @param blur f32 0 60 0.5 20 "Backdrop blur (px)"
// @param content_opacity f32 0 1 0.01 0.6 "Content opacity"
// @param saturation f32 0 2.5 0.01 1.4 "Backdrop saturation"
// @param tint color #ffffff 1 "Tint"
// @param tint_amount f32 0 1 0.01 0.12 "Tint amount"
// @param noise f32 0 0.1 0.001 0.02 "Grain"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  if (c.a <= 0.001) { return c; }
  var b = blurBg(toScreen(uv), P.blur).rgb;
  b = mix(vec3f(luma(b)), b, P.saturation);
  b = mix(b, P.tint.rgb, P.tint_amount);
  // Noise in sRGB steps, as the eye sees it.
  b = toLinear(toSrgb(b) + vec3f((hash21(uv * targetRes()) - 0.5) * P.noise));
  let w = c * P.content_opacity;
  return w + vec4f(b, 1.0) * c.a * (1.0 - w.a);
}
