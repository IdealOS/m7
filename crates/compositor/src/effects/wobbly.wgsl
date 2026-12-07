// @name Wobbly window
// @category Motion
// @tier composite
// @description Jelly window driven by spring physics: drag the window around. The corners lag behind the grab point. Stiffness and damping feed the CPU-side spring sim (see src/wobble.ts). Put it last so the shadow wobbles too. In idealos this would be a grid of vertices moved by the springs, not a per-pixel warp.
// @param amount f32 0 2 0.01 1 "Amount"
// @param stiffness f32 20 500 1 160 "Stiffness"
// @param damping f32 1 40 0.1 9 "Damping"
fn effect(uv: vec2f) -> vec4f {
  let q = clamp(contentLocal(uv), vec2f(-0.3), vec2f(1.3));
  let top = mix(lab.wob0.xy, lab.wob0.zw, q.x);
  let bot = mix(lab.wob1.xy, lab.wob1.zw, q.x);
  let off = mix(top, bot, q.y) * P.amount;
  return src(uv - cssToUV(off));
}
