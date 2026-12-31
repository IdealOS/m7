// Text drawn straight from its glyphs' outlines: a port of Eric Lengyel's Slug
// algorithm (public domain; https://github.com/EricLengyel/Slug), see curves.rs.
//
// Each glyph is a quad over its outline's box. Its outline is quadratic Bézier
// curves in em units, in `curves` (two texels a curve: p1 and p2, then p3). The
// box is cut into bands across (horizontal) and down (vertical); `bands` holds,
// for each band, where its list of curves starts and how long it is, then the
// lists, each sorted so the curves furthest along the ray come first.
//
// For each pixel the shader casts a ray to the right through the curves of its
// horizontal band, and one upward through its vertical band's, adding how much
// of the pixel each crossing covers. The two estimates are blended by how close
// to an edge each crossing is. That is exact anti-aliasing at any size, scale
// or rotation, with nothing rasterized ahead of time.
//
// The upward ray only matters where a curve passes within half a pixel of the
// pixel's centre: elsewhere it counts the same whole winding number as the
// first. The first ray sees every curve that could (they're all in its band and
// not wholly left of the pixel), so it notes whether one does, and the second
// is cast only then. On a Pi 4 that is most of a ray saved for most pixels.

struct Globals {
    viewport: vec2<f32>, // physical pixels
    _origin: vec2<f32>,
    // A transformed group's map from where its text is to the frame (see
    // quad.wgsl): curve text is drawn through it, and glyphon's never is.
    xform: vec4<f32>,
    xlate: vec2<f32>,
    aa: f32,
    transformed: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var curves: texture_2d<f32>;
@group(1) @binding(1) var bands: texture_2d<u32>;

// The width of both textures, in texels: an index k is at (k % W, k / W).
const W: u32 = 1024u;

// For profiling (slug-bench --probe), set when the pipeline is made: 0 draws
// normally; 1 skips the curves (each glyph's box filled: what rasterizing the
// quads costs); 2 casts only the horizontal ray; 3 always casts both.
const PROBE: u32 = 0u;

// How far past its edges, in em, a band takes in curves (`BAND_SLACK` in
// curves.rs).
const SLACK: f32 = 1.0 / 128.0;

struct Instance {
    @location(0) origin: vec4<f32>, // pen position on the baseline (physical px), px per em, blur (em)
    @location(1) xform: vec4<f32>,  // a 2x2 matrix, columns (x.x, x.y), (y.x, y.y): identity unless transformed
    @location(2) bbox: vec4<f32>,   // the outline's box in em units: min x, min y, max x, max y (y up)
    @location(3) color: vec4<f32>,  // linear, straight alpha
    @location(4) clip: vec4<f32>,   // x, y, w, h (physical px)
    @location(5) glyph: vec4<u32>,  // where its bands start, how many each way, flags (1: tint for the overlay, 2: even-odd; from bit 8, how much to fill out its edges, in 1024ths), its paint plus one (0 none; paint.wgsl)
};

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) em: vec2<f32>,
    @location(1) world: vec2<f32>,
    @location(2) @interpolate(flat) bbox: vec4<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) clip: vec4<f32>,
    @location(5) @interpolate(flat) glyph: vec4<u32>,
    @location(6) @interpolate(flat) blur: f32,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, inst: Instance) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let size = inst.origin.z;
    // A pixel's worth of room round the box, so edge pixels get their share,
    // and a blurred edge's reach.
    let m = inst.xform;
    let stretch = max(length(m.xy), length(m.zw));
    let pad = 1.0 / max(size * stretch * min(globals.aa, 1.0), 1e-6) + inst.origin.w;
    let lo = inst.bbox.xy - vec2<f32>(pad);
    let hi = inst.bbox.zw + vec2<f32>(pad);
    // Corner 0 is the top left on screen: em y runs up, the screen's down.
    let em = vec2<f32>(mix(lo.x, hi.x, corner.x), mix(hi.y, lo.y, corner.y));
    let local = vec2<f32>(em.x, -em.y) * size;
    let world = inst.origin.xy + m.xy * local.x + m.zw * local.y;
    var screen = world;
    if (globals.transformed > 0.5) {
        screen = globals.xform.xy * world.x + globals.xform.zw * world.y + globals.xlate;
    }
    let ndc = screen / globals.viewport * 2.0 - 1.0;
    var out: VOut;
    out.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.em = em;
    out.world = world;
    out.bbox = inst.bbox;
    out.color = inst.color;
    out.clip = inst.clip;
    out.glyph = inst.glyph;
    out.blur = inst.origin.w;
    return out;
}

fn curve_at(k: u32) -> vec4<f32> {
    return textureLoad(curves, vec2<u32>(k % W, k / W), 0);
}

fn band_at(k: u32) -> vec2<u32> {
    return textureLoad(bands, vec2<u32>(k % W, k / W), 0).xy;
}

// Which roots of a curve's crossing of the ray count, from the signs of its
// three control points' heights above it: bit 0 the first root, bit 8 the second.
fn root_code(y1: f32, y2: f32, y3: f32) -> u32 {
    let i1 = bitcast<u32>(y1) >> 31u;
    let i2 = (bitcast<u32>(y2) >> 30u) & 2u;
    let i3 = (bitcast<u32>(y3) >> 29u) & 4u;
    return (0x2E74u >> (i1 | i2 | i3)) & 0x0101u;
}

// Where along x a curve (relative to the pixel) crosses y = 0, at both roots.
fn solve_horizontal(p12: vec4<f32>, p3: vec2<f32>) -> vec2<f32> {
    let a = p12.xy - p12.zw * 2.0 + p3;
    let b = p12.xy - p12.zw;
    let d = sqrt(max(b.y * b.y - a.y * p12.y, 0.0));
    // One reciprocal for both roots: a divide is a slow op on the Pi's GPU.
    let ra = 1.0 / a.y;
    var t1 = (b.y - d) * ra;
    var t2 = (b.y + d) * ra;
    if (abs(a.y) < 1.0 / 65536.0) {
        t1 = p12.y * 0.5 / b.y;
        t2 = t1;
    }
    return vec2<f32>((a.x * t1 - b.x * 2.0) * t1 + p12.x, (a.x * t2 - b.x * 2.0) * t2 + p12.x);
}

// Where along y a curve crosses x = 0.
fn solve_vertical(p12: vec4<f32>, p3: vec2<f32>) -> vec2<f32> {
    let a = p12.xy - p12.zw * 2.0 + p3;
    let b = p12.xy - p12.zw;
    let d = sqrt(max(b.x * b.x - a.x * p12.x, 0.0));
    // One reciprocal for both roots: a divide is a slow op on the Pi's GPU.
    let ra = 1.0 / a.x;
    var t1 = (b.x - d) * ra;
    var t2 = (b.x + d) * ra;
    if (abs(a.x) < 1.0 / 65536.0) {
        t1 = p12.x * 0.5 / b.x;
        t2 = t1;
    }
    return vec2<f32>((a.y * t1 - b.y * 2.0) * t1 + p12.y, (a.y * t2 - b.y * 2.0) * t2 + p12.y);
}

// A winding number, fractional at edges, as even-odd coverage: a triangle
// wave, 0 at even numbers and 1 at odd.
fn parity(w: f32) -> f32 {
    let m = w - 2.0 * floor(w * 0.5);
    return 1.0 - abs(m - 1.0);
}

// A ray to the right from `em`, through the curves of horizontal band `band`,
// with `ppe` units an em: how much the crossings cover, a winding number,
// fractional within half a unit of an edge (a blurred shadow's rows; the
// unblurred ray in fs_main is the same, inline).
fn ray_right(em: vec2<f32>, band: u32, ppe: f32) -> f32 {
    var cov = 0.0;
    let hband = band_at(band);
    for (var i = 0u; i < hband.y; i++) {
        let k = band_at(hband.x + i).x;
        let p12 = curve_at(k * 2u) - vec4<f32>(em, em);
        let p3 = curve_at(k * 2u + 1u).xy - em;
        // The rest are all to the left of the pixel.
        if (max(max(p12.x, p12.z), p3.x) * ppe < -0.5) {
            break;
        }
        let code = root_code(p12.y, p12.w, p3.y);
        if (code != 0u) {
            let r = solve_horizontal(p12, p3) * ppe;
            if ((code & 1u) != 0u) {
                cov += saturate(r.x + 0.5);
            }
            if (code > 1u) {
                cov -= saturate(r.y + 0.5);
            }
        }
    }
    return cov;
}

// How much of a pixel text covers when drawn heavier: more of what it half covers, up to
// 1 as (c + boost * c * (1 - c)), and past it as 1 - (1 - c)^(1 + boost), which meet at 1.
// 0 changes nothing.
fn filled(c: f32, boost: f32) -> f32 {
    if (boost > 1.0) {
        return 1.0 - pow(1.0 - c, 1.0 + boost);
    }
    return c + boost * c * (1.0 - c);
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    // Worked out before any branch, as derivatives need every pixel of the quad.
    let ppe = 1.0 / max(fwidth(in.em), vec2<f32>(1e-7));
    let c = in.clip;
    if (in.world.x < c.x || in.world.y < c.y || in.world.x > c.x + c.z || in.world.y > c.y + c.w) {
        discard;
    }
    if (PROBE == 1u) {
        return vec4<f32>(in.color.rgb, in.color.a * 0.5);
    }
    let base = in.glyph.x;
    let n = in.glyph.y;
    let span = max(in.bbox.zw - in.bbox.xy, vec2<f32>(1e-6));
    let at = clamp(vec2<i32>(floor((in.em - in.bbox.xy) / span * f32(n))), vec2<i32>(0), vec2<i32>(i32(n) - 1));

    // A blurred shadow: rays to the right through rows spread over twice the
    // blur, each fading its edges over that width across, averaged; so the
    // edge fades the same down as across (a box blur), corners included.
    if (in.blur > 0.0) {
        let wide = min(ppe.x, 1.0 / (in.blur * 2.0));
        // A row every pixel down the blur, up to 32 (a blur over 16 px wide
        // spaces them out).
        let taps = u32(clamp(ceil(in.blur * 2.0 * ppe.y), 1.0, 32.0));
        var sum = 0.0;
        for (var t = 0u; t < taps; t++) {
            let dy = ((f32(t) + 0.5) / f32(taps) - 0.5) * in.blur * 2.0;
            let em = vec2<f32>(in.em.x, in.em.y + dy);
            let row = clamp(i32(floor((em.y - in.bbox.y) / span.y * f32(n))), 0, i32(n) - 1);
            var w = ray_right(em, base + u32(row), wide);
            if ((in.glyph.z & 2u) != 0u) {
                w = parity(w);
            }
            sum += saturate(abs(w));
        }
        let coverage = sum / f32(taps);
        if (coverage <= 0.0) {
            discard;
        }
        return vec4<f32>(in.color.rgb, in.color.a * coverage);
    }

    // A ray to the right, through the curves crossing this pixel's row.
    var xcov = 0.0;
    var xwgt = 0.0;
    // Whether a curve comes within half a pixel, so the second ray is needed.
    // Its band holds only the curves in its rows and a little way past them,
    // so this close to a band's edge one just over it could: count that as near.
    let rows = (vec2<f32>(f32(at.y), f32(at.y + 1)) / f32(n) * span.y + in.bbox.y - in.em.y) * ppe.y;
    let reach = 0.5 - SLACK * ppe.y;
    var near = PROBE == 3u || rows.x > -reach || rows.y < reach;
    let hband = band_at(base + u32(at.y));
    for (var i = 0u; i < hband.y; i++) {
        let k = band_at(hband.x + i).x;
        let p12 = curve_at(k * 2u) - vec4<f32>(in.em, in.em);
        let p3 = curve_at(k * 2u + 1u).xy - in.em;
        // The rest are all to the left of the pixel.
        let hi = vec2<f32>(max(max(p12.x, p12.z), p3.x), max(max(p12.y, p12.w), p3.y)) * ppe;
        if (hi.x < -0.5) {
            break;
        }
        let lo = vec2<f32>(min(min(p12.x, p12.z), p3.x), min(min(p12.y, p12.w), p3.y)) * ppe;
        near = near || all(lo <= vec2<f32>(0.5) & hi >= vec2<f32>(-0.5));
        let code = root_code(p12.y, p12.w, p3.y);
        if (code != 0u) {
            let r = solve_horizontal(p12, p3) * ppe.x;
            if ((code & 1u) != 0u) {
                xcov += saturate(r.x + 0.5);
                xwgt = max(xwgt, saturate(1.0 - abs(r.x) * 2.0));
            }
            if (code > 1u) {
                xcov -= saturate(r.y + 0.5);
                xwgt = max(xwgt, saturate(1.0 - abs(r.y) * 2.0));
            }
        }
    }

    // A ray upward, through the curves crossing this pixel's column: when no
    // curve is near, the same whole winding number as the first.
    var ycov = 0.0;
    var ywgt = 0.0;
    let vband = band_at(base + n + u32(at.x));
    var vcount = vband.y;
    if (!near || PROBE == 2u) {
        ycov = xcov;
        vcount = 0u;
    }
    for (var i = 0u; i < vcount; i++) {
        let k = band_at(vband.x + i).x;
        let p12 = curve_at(k * 2u) - vec4<f32>(in.em, in.em);
        let p3 = curve_at(k * 2u + 1u).xy - in.em;
        if (max(max(p12.y, p12.w), p3.y) * ppe.y < -0.5) {
            break;
        }
        let code = root_code(p12.x, p12.z, p3.x);
        if (code != 0u) {
            let r = solve_vertical(p12, p3) * ppe.y;
            if ((code & 1u) != 0u) {
                ycov -= saturate(r.x + 0.5);
                ywgt = max(ywgt, saturate(1.0 - abs(r.x) * 2.0));
            }
            if (code > 1u) {
                ycov += saturate(r.y + 0.5);
                ywgt = max(ywgt, saturate(1.0 - abs(r.y) * 2.0));
            }
        }
    }

    // Even-odd (flag 2, a path's fill rule): inside where the winding is odd.
    // A fractional winding (a pixel an edge crosses) goes to 1 at odd, 0 at even.
    if ((in.glyph.z & 2u) != 0u) {
        xcov = parity(xcov);
        ycov = parity(ycov);
    }
    // Nonzero winding: the two rays' estimates, each weighted by how near its
    // closest crossing is, and never less than the smaller of them.
    let blended = abs(xcov * xwgt + ycov * ywgt) / max(xwgt + ywgt, 1.0 / 65536.0);
    var coverage = saturate(max(blended, min(abs(xcov), abs(ycov))));
    if (coverage <= 0.0) {
        discard;
    }
    // Text drawn heavier (`curves::boost`), as glyphon's shader does; 0 changes nothing.
    coverage = filled(coverage, f32(in.glyph.z >> 8u) / 1024.0);
    var color = in.color;
    // Gradient text: its paint under its colour, where the pixel is before any
    // transform, as the paint's box is.
    if (in.glyph.w != 0u) {
        color = painted(color, in.glyph.w - 1u, in.world);
    }
    if ((in.glyph.z & 1u) != 0u) {
        // The renderer overlay: curve text in orange.
        color = vec4<f32>(mix(color.rgb, vec3<f32>(1.0, 0.25, 0.0), 0.75), color.a);
    }
    return vec4<f32>(color.rgb, color.a * coverage);
}
