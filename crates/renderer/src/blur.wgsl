// The blurs a shader node's effect samples (see shader.rs, `Blur`): made ahead of
// the effect, and kept while the picture, the node's size and the radius stay the
// same. A picture is boxed down by `d` (a power of two) into a texture with a clear
// margin round it, then blurred across and down with a Gaussian, so the effect
// takes one bilinear read where the prelude's disk took 64.
//
// Everything is premultiplied, as the prelude's blur gave it.

struct Pass {
  // prep: the output's uv to target px, x = map.x + u * map.z, y = map.y + v * map.w
  map: vec4f,
  // prep: 1 / the target's size (xy), d (z), samples a side (w)
  box: vec4f,
  // prep_src: target uv to the source's uv, offset xy, scale zw (the layer's uv)
  src_uv: vec4f,
  // blur: one texel's step in uv (xy), the centre's weight (z), taps (w)
  dir: vec4f,
  // blur: x the offset in texels, y the weight, of each tap pair (one side)
  taps: array<vec4f, 8>,
};
@group(0) @binding(0) var input: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> pass_: Pass;

struct VOut {
  @builtin(position) pos: vec4f,
  @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> VOut {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VOut;
  o.pos = vec4f(p[i], 0.0, 1.0);
  o.uv = vec2f(p[i].x * 0.5 + 0.5, 0.5 - p[i].y * 0.5);
  return o;
}

fn premul(c: vec4f) -> vec4f { return vec4f(c.rgb * c.a, c.a); }

// The mean of n x n reads across the d x d target pixels under this output pixel.
fn boxed(uv: vec2f, from_src: bool) -> vec4f {
  let px = pass_.map.xy + uv * pass_.map.zw;
  let d = pass_.box.z;
  let n = u32(pass_.box.w);
  var acc = vec4f(0.0);
  for (var j = 0u; j < n; j++) {
    for (var i = 0u; i < n; i++) {
      let o = (vec2f(f32(i), f32(j)) + 0.5) / f32(n) - 0.5;
      let t = (px + o * d) * pass_.box.xy;
      if (from_src) {
        // As the prelude's src: clear outside the picture.
        let q = pass_.src_uv.xy + t * pass_.src_uv.zw;
        if (all(q >= vec2f(0.0)) && all(q <= vec2f(1.0))) {
          acc += premul(textureSampleLevel(input, samp, q, 0.0));
        }
      } else {
        // As the prelude's bgScreen: the backdrop, stretched over the node.
        acc += premul(textureSampleLevel(input, samp, t, 0.0));
      }
    }
  }
  return acc / f32(n * n);
}

@fragment
fn prep_src(in: VOut) -> @location(0) vec4f { return boxed(in.uv, true); }

@fragment
fn prep_bg(in: VOut) -> @location(0) vec4f { return boxed(in.uv, false); }

// One direction of the Gaussian: each pair of taps is one bilinear read between them.
@fragment
fn blur(in: VOut) -> @location(0) vec4f {
  let step = pass_.dir.xy;
  var acc = textureSampleLevel(input, samp, in.uv, 0.0) * pass_.dir.z;
  let n = u32(pass_.dir.w);
  for (var i = 0u; i < n; i++) {
    let k = pass_.taps[i];
    acc += (textureSampleLevel(input, samp, in.uv + step * k.x, 0.0)
      + textureSampleLevel(input, samp, in.uv - step * k.x, 0.0)) * k.y;
  }
  return acc;
}
