// @name Zoom open / close
// @category Transition
// @tier composite
// @description Scales and fades the window from its center as progress() goes from 0 (closed) to 1 (open). progress() is already eased, as idealos's Animator gives it; pick the easing in the top bar. In idealos this is just the composite rect scaled.
// @param min_scale f32 0 1 0.01 0.6 "Start scale"
// @param fade bool 1 "Fade"
fn effect(uv: vec2f) -> vec4f {
  let e = clamp(progress(), 0.0, 1.0);
  let s = max(mix(P.min_scale, 1.0, e), 0.001);
  let cc = (layer.content.xy + layer.content.zw) * 0.5;
  let q = cc + (uv - cc) / s;
  return src(q) * mix(1.0, e, P.fade);
}
