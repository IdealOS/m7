// @name Grayscale / sepia
// @category Color
// @tier composite
// @param grayscale f32 0 1 0.01 1 "Grayscale"
// @param sepia f32 0 1 0.01 0 "Sepia"
fn effect(uv: vec2f) -> vec4f {
  let c = src(uv);
  // Graded in sRGB, as CSS filters are.
  var rgb = toSrgb(unpremul(c));
  rgb = mix(rgb, vec3f(luma(rgb)), P.grayscale);
  let sep = vec3f(
    dot(rgb, vec3f(0.393, 0.769, 0.189)),
    dot(rgb, vec3f(0.349, 0.686, 0.168)),
    dot(rgb, vec3f(0.272, 0.534, 0.131)));
  rgb = mix(rgb, sep, P.sepia);
  return vec4f(toLinear(clamp(rgb, vec3f(0.0), vec3f(1.0))) * c.a, c.a);
}
