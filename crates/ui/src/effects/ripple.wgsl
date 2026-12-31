// @name Click ripple
// @category Motion
// @tier composite
// @description A water ripple expanding from wherever you click or tap.
// @param amplitude f32 0 30 0.1 7 "Amplitude (px)"
// @param wavelength f32 4 120 0.5 32 "Wavelength (px)"
// @param speed f32 50 1200 1 420 "Speed (px/s)"
// @param decay f32 0.2 6 0.05 1.6 "Decay"
fn effect(uv: vec2f) -> vec4f {
  let t = lab.mouse.w;
  let p = uvToCss(uv - lab.click.xy);
  let r = length(p);
  let front = t * P.speed;
  let k = 6.2831853 / P.wavelength;
  let env = exp(-t * P.decay) * exp(-abs(r - front) / (P.wavelength * 1.5));
  let off = (p / max(r, 1e-4)) * sin((r - front) * k) * P.amplitude * env;
  return src(uv + cssToUV(off));
}
