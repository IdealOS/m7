// @name Border & outer glow
// @category Shape
// @tier shape
// @description Inner hairline border plus an optional glow outside the window edge (focus ring style).
// @param width f32 0 8 0.25 1 "Border width (px)"
// @param color color #ffffff 0.25 "Border color"
// @param radius f32 0 60 0.5 12 "Corner radius (px)"
// @param glow f32 0 60 0.5 0 "Glow size (px)"
// @param glow_strength f32 0 1 0.01 0.6 "Glow strength"
// @param glow_color color #7c9cff 1 "Glow color"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  let d = contentSD(uv, P.radius);
  let hw = P.width * 0.5;
  let line = (1.0 - smoothstep(hw - 0.5, hw + 0.5, abs(d + hw))) * step(0.01, P.width);
  let bcol = vec4f(P.color.rgb, 1.0) * (line * P.color.a);
  var o = bcol + c * (1.0 - bcol.a);
  let g = select(0.0, exp(-max(d, 0.0) / max(P.glow * 0.4, 0.01)) * smoothstep(-0.5, 0.5, d) * P.glow_strength, P.glow > 0.0);
  let gcol = vec4f(P.glow_color.rgb, 1.0) * (g * P.glow_color.a);
  o = o + gcol * (1.0 - o.a);
  return o;
}
