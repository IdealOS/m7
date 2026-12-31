// @name Glitch
// @category Stylize
// @tier composite
// @description Random horizontal band shifts with RGB split.
// @param intensity f32 0 1 0.01 0.4 "Intensity"
// @param speed f32 0 30 0.1 8 "Speed"
// @param band f32 2 80 0.5 16 "Band height (px)"
fn effect(uv: vec2f) -> vec4f {
  let t = floor(seconds() * P.speed);
  let row = floor(uvToCss(uv).y / P.band);
  let h = hash21(vec2f(row, t));
  var off = 0.0;
  if (h > 1.0 - P.intensity * 0.5) { off = (hash21(vec2f(t, row)) - 0.5) * 0.12 * P.intensity; }
  let split = cssToUV(vec2f(P.intensity * 8.0 * hash21(vec2f(t, 1.7)), 0.0)).x;
  let r = src(uv + vec2f(off + split, 0.0));
  let g = src(uv + vec2f(off, 0.0));
  let b = src(uv + vec2f(off - split, 0.0));
  return vec4f(r.r, g.g, b.b, max(max(r.a, g.a), b.a));
}
