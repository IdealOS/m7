// @name Rounded corners
// @category Shape
// @tier composite
// @description Clips the window to a rounded rectangle. Put it first: anything outside the window (e.g. a shadow) is clipped too.
// @param radius f32 0 60 0.5 12 "Radius (px)"
// @param softness f32 0.01 4 0.01 1 "Edge softness (px)"
fn effect(uv: vec2f) -> vec4f {
  let d = contentSD(uv, P.radius);
  let s = max(P.softness, 0.01);
  return src(uv) * (1.0 - smoothstep(-s * 0.5, s * 0.5, d));
}
