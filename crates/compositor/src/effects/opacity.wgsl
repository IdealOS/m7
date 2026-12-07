// @name Opacity
// @category Shape
// @tier composite
// @description Uniform transparency for the whole surface.
// @param amount f32 0 1 0.01 0.85 "Opacity"
fn effect(uv: vec2f) -> vec4f {
  return src(uv) * P.amount;
}
