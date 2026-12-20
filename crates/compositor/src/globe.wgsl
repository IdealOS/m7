// @name Globe
// @category Generate
// @tier screen
// @description The Earth as the sun lights it: the source is its day side and the backdrop its night lights, both whole-world maps (equirectangular: longitude across, latitude down).
// @param sun_lat f32 -90 90 0.1 0 "Sun latitude"
// @param sun_lon f32 -180 180 0.1 0 "Sun longitude"
// @param view_lat f32 -90 90 0.1 20 "View latitude"
// @param view_lon f32 -180 180 0.1 0 "View longitude"
// @param size f32 0.1 1 0.01 0.84 "Size"
// @param space color #02040a 1 "Space"
//
// No mesh: each pixel's ray meets the sphere (seen from far off, so straight
// on), the point it meets turns into a latitude and longitude, and the two maps
// are read there and blended by the sun's height over that point's horizon.

const PI: f32 = 3.14159265;

// The unit vector from the Earth's centre to a latitude and longitude, degrees:
// x towards (0, 0), y towards (0, 90 E), z north.
fn toward(lat: f32, lon: f32) -> vec3f {
  let a = radians(lat);
  let o = radians(lon);
  return vec3f(cos(a) * cos(o), cos(a) * sin(o), sin(a));
}

fn effect(uv: vec2f) -> vec4f {
  let res = targetRes();
  let radius = min(res.x, res.y) * 0.5 * P.size; // physical px
  // Where the pixel is over the disc, -1 to 1 across it, up positive.
  let p = (uv * res - res * 0.5) / radius * vec2f(1.0, -1.0);
  let r = length(p);
  let px = 1.0 / radius;
  // The disc's edge, smoothed over a pixel.
  let inside = 1.0 - smoothstep(1.0 - px, 1.0 + px, r);
  if (inside <= 0.0) {
    return vec4f(P.space.rgb, 1.0);
  }
  let sun = toward(P.sun_lat, P.sun_lon);

  // The point the ray meets, in view space (z towards the viewer), then turned
  // into the Earth's: the view looks at (view_lat, view_lon) with north up.
  let z = sqrt(max(1.0 - r * r, 0.0));
  let o = radians(P.view_lon);
  let a = radians(P.view_lat);
  let east = vec3f(-sin(o), cos(o), 0.0);
  let north = vec3f(-sin(a) * cos(o), -sin(a) * sin(o), cos(a));
  let facing = toward(P.view_lat, P.view_lon);
  let w = normalize(east * p.x + north * p.y + facing * z);

  let lat = asin(clamp(w.z, -1.0, 1.0));
  let lon = atan2(w.y, w.x);
  let map = vec2f(lon / (2.0 * PI) + 0.5, 0.5 - lat / PI);
  let day = textureSampleLevel(tex, samp, map, 0.0).rgb;
  let night = textureSampleLevel(backdrop, backdrop_samp, map, 0.0).rgb;

  // The sun's height over this point's horizon, as a sine: dusk spreads over
  // about 6 degrees either side of the line where it sets.
  let mu = dot(w, sun);
  let daylight = smoothstep(-0.1, 0.1, mu);
  let lit = day * (0.3 + 0.7 * sqrt(clamp(mu, 0.0, 1.0)));
  // Night lights show where it's dark, the brighter the darker.
  let dark = night * (1.0 - smoothstep(-0.15, 0.05, mu)) * 1.4;
  var c = mix(dark, lit, daylight);
  // Air thickens towards the edge, lit by day.
  let rim = pow(1.0 - z, 3.0) * daylight;
  c = mix(c, vec3f(0.35, 0.55, 1.0), rim * 0.5);
  return vec4f(mix(P.space.rgb, c, inside), 1.0);
}
