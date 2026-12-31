// @name CRT monitor
// @category Stylize
// @tier screen
// @description Barrel curvature, scanlines, RGB aperture mask and vignette. Best on the Screen stack.
// @param curvature f32 0 0.6 0.005 0.12 "Curvature"
// @param scanlines f32 0 1 0.01 0.35 "Scanlines"
// @param pitch f32 1 10 0.1 3 "Line pitch (px)"
// @param mask f32 0 1 0.01 0.25 "RGB mask"
// @param vignette f32 0 1 0.01 0.5 "Vignette"
fn effect(uv: vec2f) -> vec4f {
  var q = uv * 2.0 - 1.0;
  q = q * (1.0 + P.curvature * (q.yx * q.yx));
  let cuv = q * 0.5 + 0.5;
  if (any(cuv < vec2f(0.0)) || any(cuv > vec2f(1.0))) {
    return vec4f(0.0, 0.0, 0.0, select(0.0, 1.0, fullFrame()));
  }
  let c = src(cuv);
  let y = cuv.y * targetRes().y / displayScale();
  let s = 1.0 - P.scanlines * (0.5 + 0.5 * cos(6.2831853 * y / max(P.pitch, 1.0)));
  let mi = u32(floor(uv.x * targetRes().x)) % 3u;
  var mask = vec3f(1.0 - P.mask);
  mask[mi] = 1.0;
  var rgb = c.rgb * s * mask * (1.0 + P.mask * 0.6);
  let v = 16.0 * cuv.x * cuv.y * (1.0 - cuv.x) * (1.0 - cuv.y);
  rgb *= mix(1.0, pow(v, 0.25), P.vignette);
  return vec4f(rgb, c.a);
}
