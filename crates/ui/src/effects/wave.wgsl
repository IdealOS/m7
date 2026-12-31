// @name Wave
// @category Motion
// @tier composite
// @description Sine-wave displacement (flag / underwater look).
// @param amplitude f32 0 30 0.1 4 "Amplitude (px)"
// @param frequency f32 0.2 12 0.1 2.5 "Waves across window"
// @param speed f32 0 12 0.1 2 "Speed"
// @param vertical bool 0 "Vertical"
fn effect(uv: vec2f) -> vec4f {
  let q = contentLocal(uv);
  let ph = seconds() * P.speed;
  var off = vec2f(0.0);
  if (P.vertical > 0.5) {
    off.y = sin(q.x * P.frequency * 6.2831853 + ph);
  } else {
    off.x = sin(q.y * P.frequency * 6.2831853 + ph);
  }
  return src(uv - cssToUV(off * P.amplitude));
}
