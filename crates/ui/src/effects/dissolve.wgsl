// @name Dissolve (close)
// @category Transition
// @tier composite
// @description Burns the window away along a noise front as progress() falls from 1 (shown) to 0 (gone). Drive it with the transition controls in the top bar.
// @param edge f32 0.005 0.3 0.001 0.06 "Edge width"
// @param scale f32 2 120 0.5 28 "Noise scale (px)"
// @param color color #ff8a2a 1 "Edge color"
fn effect(uv: vec2f) -> vec4f {
  let p = 1.0 - progress();
  let c = src(uv);
  let n = fbm(uvToCss(uv) / max(P.scale, 1.0));
  let nn = clamp((n - 0.2) / 0.6, 0.0, 1.0);
  let th = mix(-P.edge, 1.0, p);
  if (nn < th) { return vec4f(0.0); }
  let e = 1.0 - smoothstep(th, th + P.edge, nn);
  let burn = vec4f(P.color.rgb * c.a, c.a);
  return mix(c, burn, e);
}
