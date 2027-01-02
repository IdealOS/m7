struct VertexInput {
    @builtin(vertex_index) vertex_idx: u32,
    @location(0) pos: vec2<i32>,
    @location(1) dim: u32,
    @location(2) uv: u32,
    @location(3) color: u32,
    @location(4) content_type_with_srgb: u32,
    @location(5) depth: f32,
    // moxon: which paint colours it, plus one (0 for none).
    @location(6) paint: u32,
}

struct VertexOutput {
    @invariant @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) @interpolate(flat) content_type: u32,
    // moxon: its paint, and where the pixel is (viewport px) for the paint.
    @location(3) @interpolate(flat) paint: u32,
    @location(4) frame: vec2<f32>,
    // moxon: how much to fill out its edges (`Viewport::set_weight`).
    @location(5) @interpolate(flat) boost: f32,
};

struct Params {
    screen_resolution: vec2<u32>,
    // moxon: how much heavier to draw dark text, 0 to 2.
    weight: f32,
    _pad: u32,
};

@group(0) @binding(0)
var color_atlas_texture: texture_2d<f32>;

@group(0) @binding(1)
var mask_atlas_texture: texture_2d<f32>;

@group(0) @binding(2)
var atlas_sampler: sampler;

@group(1) @binding(0)
var<uniform> params: Params;

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    } else {
        return pow((c + 0.055) / 1.055, 2.4);
    }
}

@vertex
fn vs_main(in_vert: VertexInput) -> VertexOutput {
    var pos = in_vert.pos;
    let width = in_vert.dim & 0xffffu;
    let height = (in_vert.dim & 0xffff0000u) >> 16u;
    let color = in_vert.color;
    var uv = vec2<u32>(in_vert.uv & 0xffffu, (in_vert.uv & 0xffff0000u) >> 16u);
    let v = in_vert.vertex_idx;

    let corner_position = vec2<u32>(
        in_vert.vertex_idx & 1u,
        (in_vert.vertex_idx >> 1u) & 1u,
    );

    let corner_offset = vec2<u32>(width, height) * corner_position;

    uv = uv + corner_offset;
    pos = pos + vec2<i32>(corner_offset);

    var vert_output: VertexOutput;

    vert_output.position = vec4<f32>(
        2.0 * vec2<f32>(pos) / vec2<f32>(params.screen_resolution) - 1.0,
        in_vert.depth,
        1.0,
    );

    vert_output.position.y *= -1.0;
    vert_output.paint = in_vert.paint;
    vert_output.frame = vec2<f32>(pos);

    let content_type = in_vert.content_type_with_srgb & 0xffffu;
    let srgb = (in_vert.content_type_with_srgb & 0xffff0000u) >> 16u;

    switch srgb {
        case 0u: {
            vert_output.color = vec4<f32>(
                f32((color & 0x00ff0000u) >> 16u) / 255.0,
                f32((color & 0x0000ff00u) >> 8u) / 255.0,
                f32(color & 0x000000ffu) / 255.0,
                f32((color & 0xff000000u) >> 24u) / 255.0,
            );
        }
        case 1u: {
            vert_output.color = vec4<f32>(
                srgb_to_linear(f32((color & 0x00ff0000u) >> 16u) / 255.0),
                srgb_to_linear(f32((color & 0x0000ff00u) >> 8u) / 255.0),
                srgb_to_linear(f32(color & 0x000000ffu) / 255.0),
                f32((color & 0xff000000u) >> 24u) / 255.0,
            );
        }
        default: {}
    }

    // moxon: the darker the text the more, as blending in linear light thins dark text and
    // not light. Past 1, dark greys gain as much as black, and lighter ones nothing. Not
    // under a paint, whose colours are its own.
    vert_output.boost = 0.0;
    if (params.weight > 0.0 && in_vert.paint == 0u) {
        let light = dot(vert_output.color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let level = sqrt(clamp(light, 0.0, 1.0));
        vert_output.boost = min(params.weight, 1.0) * (1.0 - level)
            + 2.0 * max(params.weight - 1.0, 0.0) * (1.0 - smoothstep(0.35, 0.6, level));
    }

    var dim: vec2<u32> = vec2(0u);
    switch content_type {
        case 0u: {
            dim = textureDimensions(color_atlas_texture);
            break;
        }
        case 1u: {
            dim = textureDimensions(mask_atlas_texture);
            break;
        }
        default: {}
    }

    vert_output.content_type = content_type;

    vert_output.uv = vec2<f32>(uv) / vec2<f32>(dim);

    return vert_output;
}

// moxon: How much of a pixel text covers when drawn heavier: more of what it half covers, up to
// 1 as (c + boost * c * (1 - c)), and past it as 1 - (1 - c)^(1 + boost), which meet at 1.
// 0 changes nothing.
fn filled(c: f32, boost: f32) -> f32 {
    if (boost > 1.0) {
        return 1.0 - pow(1.0 - c, 1.0 + boost);
    }
    return c + boost * c * (1.0 - c);
}

@fragment
fn fs_main(in_frag: VertexOutput) -> @location(0) vec4<f32> {
    switch in_frag.content_type {
        case 0u: {
            return textureSampleLevel(color_atlas_texture, atlas_sampler, in_frag.uv, 0.0);
        }
        case 1u: {
            // moxon: a paint under its colour.
            var color = in_frag.color;
            if (in_frag.paint != 0u) {
                color = painted(color, in_frag.paint - 1u, in_frag.frame);
            }
            // moxon: with no boost, the coverage exactly as it is.
            let c = textureSampleLevel(mask_atlas_texture, atlas_sampler, in_frag.uv, 0.0).x;
            return vec4<f32>(color.rgb, color.a * filled(c, in_frag.boost));
        }
        default: {
            return vec4<f32>(0.0);
        }
    }
}

