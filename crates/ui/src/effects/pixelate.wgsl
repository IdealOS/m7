// @name Pixelate
// @category Stylize
// @tier composite
// @param size f32 1 48 0.5 8 "Pixel size (px)"
fn effect(uv: vec2f) -> vec4f {
  let cell = cssToUV(vec2f(P.size));
  return src((floor(uv / cell) + 0.5) * cell);
}
