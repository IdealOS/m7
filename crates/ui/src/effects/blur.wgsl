// @name Gaussian blur
// @category Stylize
// @tier layer
// @param radius f32 0 40 0.25 6 "Radius (px)"
fn effect(uv: vec2f) -> vec4f {
  return blurSrc(uv, P.radius);
}
