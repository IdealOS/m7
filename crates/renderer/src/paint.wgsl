// Text's paints: a gradient laid out across a box, which colours the glyphs of
// text that clips its background to itself (CSS's `background-clip: text`).
// Shared by the curves shader (curves.wgsl) and glyphon's (its `Cache::with_paint`),
// each after gradient.wgsl; both bind the paints at group 2, binding 0. A paint
// is a whole gradient, so `paint` finds its colour at any pixel of the box.

struct Paint {
    rect: vec4<f32>,               // the box it's laid out across: x, y, w, h (physical px)
    line: vec4<f32>,               // as a gradient quad's (render.rs's `ramp`)
    kind: vec4<f32>,               // its kind (KIND_*), unused, unused, unused
    colors: array<vec4<f32>, 16>,  // premultiplied sRGB
    stops: array<vec4<f32>, 4>,
};

@group(2) @binding(0) var<storage, read> paints: array<Paint>;

fn paint_stop(n: u32, k: u32) -> f32 {
    return paints[n].stops[k >> 2u][k & 3u];
}

// Paint `n`'s colour at `frame` (physical px, where its box is), linear and
// straight alpha: from the segment it's in, found as quad.wgsl's are.
fn paint(n: u32, frame: vec2<f32>) -> vec4<f32> {
    let rect = paints[n].rect;
    let kind = paints[n].kind.x;
    // Every kind of gradient, so `full`: one text shader draws them all.
    let along_t = along(frame - rect.xy, rect.zw, kind, paints[n].line, true);
    var t: f32;
    var s: Segment;
    if (many(kind)) {
        let stops = paints[n].stops;
        t = repeated(along_t, kind, stops[0].x, stops[3].w, true);
        let i = past(t, stops);
        s = Segment(i, paint_stop(n, i), paint_stop(n, i + 1u));
    } else {
        let sa = paints[n].stops[0];
        let sb = paints[n].stops[1];
        t = repeated(along_t, kind, sa.x, sb.w, true);
        s = few_segment(t, sa, sb);
    }
    let c = mix(paints[n].colors[s.i], paints[n].colors[s.i + 1u], between(t, s.a, s.b));
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(to_linear(c.rgb / c.a), c.a);
}

// `color` (linear, straight alpha) over paint `n` at `frame`: a glyph's own
// colour, transparent for the paint alone, as CSS draws text over its clipped
// background.
fn painted(color: vec4<f32>, n: u32, frame: vec2<f32>) -> vec4<f32> {
    let under = paint(n, frame);
    let a = color.a + under.a * (1.0 - color.a);
    if (a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>((color.rgb * color.a + under.rgb * under.a * (1.0 - color.a)) / a, a);
}
