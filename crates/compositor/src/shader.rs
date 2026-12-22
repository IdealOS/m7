//! The `shader` node ([`protocol::NodeKind::Shader`]): one of the compositor's
//! built-in effects run over a picture on the GPU, with parameters the app sets.
//! Apps name an effect; they never supply code.
//!
//! The effects are Shader Lab's effect files (github.com/joshmarinacci/shader-lab),
//! in `effects/`: `fn effect(uv: vec2f) -> vec4f`, with its parameters declared
//! in comment lines,
//!
//! ```text
//! // @param blur f32 0 80 0.5 36 "Blur (px)"     key, min, max, step, default, label
//! // @param inset bool 0 "Inset"                  read as an f32, 0 or 1
//! // @param color color #000000 1 "Color"         a vec4f, linear in WGSL
//! ```
//!
//! from which a `Params` struct is made (colours first, then the numbers), bound
//! as `P`. The prelude (`shader_prelude.wgsl`) gives it the same inputs and helpers
//! Shader Lab's does, so an effect runs here as it does there.
//!
//! Each frame the node draws, [`ShaderRunner::run`] renders the effect into a
//! texture of the node's size, which is then drawn as any image is.

use crate::gpu_work;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use protocol::NodeId;
use serde_json::Value;

use crate::image::Image;
use crate::render::rgba_bytes;

/// What every effect is put after.
pub const PRELUDE: &str = include_str!("shader_prelude.wgsl");

/// The built-in effects, by name: Shader Lab's library.
pub const EFFECTS: &[(&str, &str)] = &[
    ("bloom", include_str!("effects/bloom.wgsl")),
    ("blur", include_str!("effects/blur.wgsl")),
    ("border", include_str!("effects/border.wgsl")),
    ("chromatic", include_str!("effects/chromatic.wgsl")),
    ("color_adjust", include_str!("effects/color_adjust.wgsl")),
    ("crt", include_str!("effects/crt.wgsl")),
    ("dissolve", include_str!("effects/dissolve.wgsl")),
    ("duotone", include_str!("effects/duotone.wgsl")),
    ("edge_neon", include_str!("effects/edge_neon.wgsl")),
    ("frosted", include_str!("effects/frosted.wgsl")),
    ("glitch", include_str!("effects/glitch.wgsl")),
    ("grain", include_str!("effects/grain.wgsl")),
    ("grayscale_sepia", include_str!("effects/grayscale_sepia.wgsl")),
    ("invert", include_str!("effects/invert.wgsl")),
    ("lens", include_str!("effects/lens.wgsl")),
    ("liquid_glass", include_str!("effects/liquid_glass.wgsl")),
    ("opacity", include_str!("effects/opacity.wgsl")),
    ("pixelate", include_str!("effects/pixelate.wgsl")),
    ("ripple", include_str!("effects/ripple.wgsl")),
    ("rounded", include_str!("effects/rounded.wgsl")),
    ("shadow", include_str!("effects/shadow.wgsl")),
    ("sheen", include_str!("effects/sheen.wgsl")),
    ("vignette", include_str!("effects/vignette.wgsl")),
    ("wave", include_str!("effects/wave.wgsl")),
    ("wobbly", include_str!("effects/wobbly.wgsl")),
    ("zoom", include_str!("effects/zoom.wgsl")),
];

/// The desktop's own effects, written the same way but not Shader Lab's: the
/// globe background (`globe.wgsl`, see [`crate::background`]), which reads two
/// pictures.
pub const DESKTOP_EFFECTS: &[(&str, &str)] = &[("globe", include_str!("globe.wgsl"))];

/// Built-in effect `name`'s code.
pub fn effect(name: &str) -> Option<&'static str> {
    EFFECTS.iter().chain(DESKTOP_EFFECTS).find(|(n, _)| *n == name).map(|(_, code)| *code)
}

/// The most `@param`s an effect may declare; more are left out.
pub const MAX_PARAMS: usize = 32;

/// The most a target's side may be, physical pixels.
const MAX_SIDE: u32 = 4096;

/// What a `@param` holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamKind {
    Number,
    Bool,
    Color,
}

/// One `// @param` line.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamDef {
    pub key: String,
    pub kind: ParamKind,
    /// A number's (or a bool's, 0 or 1) in `[0]`; a colour's as picked: sRGB and
    /// straight alpha.
    pub default: [f32; 4],
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A colour as `#rgb`, `#rrggbb` or `#rrggbbaa`, in 0 to 1.
fn hex(s: &str) -> Option<[f32; 4]> {
    let h = s.strip_prefix('#')?;
    let h: String = match h.len() {
        3 => h.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => h.to_owned(),
        _ => return None,
    };
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok().map(|b| f32::from(b) / 255.0);
    Some([byte(0)?, byte(2)?, byte(4)?, if h.len() == 8 { byte(6)? } else { 1.0 }])
}

/// The `@param`s `code` declares, in order. A line it can't read, or a key it has
/// already seen, is left out, as Shader Lab does.
pub fn params_of(code: &str) -> Vec<ParamDef> {
    let mut defs: Vec<ParamDef> = Vec::new();
    for line in code.lines() {
        let Some(rest) = line.trim_start().strip_prefix("//").map(str::trim_start) else { continue };
        let Some(rest) = rest.strip_prefix("@param") else { continue };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let toks: Vec<&str> = rest.split_whitespace().collect();
        let (Some(&key), Some(&ty)) = (toks.first(), toks.get(1)) else { continue };
        if !is_ident(key) || defs.iter().any(|d| d.key == key) || defs.len() >= MAX_PARAMS {
            continue;
        }
        let num = |i: usize| toks.get(i).and_then(|t| t.parse::<f32>().ok()).filter(|n| n.is_finite());
        let (kind, default) = match ty {
            "f32" => (ParamKind::Number, [num(5).unwrap_or(0.0), 0.0, 0.0, 0.0]),
            "bool" => (ParamKind::Bool, [if num(2).unwrap_or(0.0) > 0.0 { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]),
            "color" => {
                let [r, g, b, _] = toks.get(2).and_then(|t| hex(t)).unwrap_or([1.0; 4]);
                (ParamKind::Color, [r, g, b, num(3).unwrap_or(1.0)])
            }
            _ => continue,
        };
        defs.push(ParamDef { key: key.to_owned(), kind, default });
    }
    defs
}

/// The order `Params` holds `defs` in: colours first (16 bytes each), then the
/// numbers (4 each).
fn ordered(defs: &[ParamDef]) -> impl Iterator<Item = &ParamDef> {
    let colors = defs.iter().filter(|d| d.kind == ParamKind::Color);
    colors.chain(defs.iter().filter(|d| d.kind != ParamKind::Color))
}

/// The WGSL `Params` struct for `defs`.
pub fn params_struct(defs: &[ParamDef]) -> String {
    let mut fields: Vec<String> = ordered(defs)
        .map(|d| match d.kind {
            ParamKind::Color => format!("  {}: vec4f,", d.key),
            _ => format!("  {}: f32,", d.key),
        })
        .collect();
    if fields.is_empty() {
        fields.push("  _unused: vec4f,".into());
    }
    format!("struct Params {{\n{}\n}};\n", fields.join("\n"))
}

/// sRGB to linear light, one channel.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// The value `v` gives a param of `kind`: a number, a bool, or a colour as a hex
/// string or `[r, g, b]` / `[r, g, b, a]` in 0 to 1 (sRGB).
fn value_of(kind: ParamKind, v: &Value) -> Option<[f32; 4]> {
    let f = |v: &Value| v.as_f64().map(|n| n as f32).filter(|n| n.is_finite());
    match kind {
        ParamKind::Number => Some([f(v)?, 0.0, 0.0, 0.0]),
        ParamKind::Bool => {
            let on = v.as_bool().or_else(|| f(v).map(|n| n > 0.5))?;
            Some([if on { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0])
        }
        ParamKind::Color => match v {
            Value::String(s) => hex(s),
            Value::Array(a) if a.len() == 3 || a.len() == 4 => {
                let c: Option<Vec<f32>> = a.iter().map(f).collect();
                let c = c?;
                Some([c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0)])
            }
            _ => None,
        },
    }
}

/// The bytes of `Params` for `defs`, with `values` (an object, by key) over their
/// defaults: colours converted to linear light, as Shader Lab does. Padded to a
/// whole 16 bytes, and never empty.
pub fn pack(defs: &[ParamDef], values: Option<&Value>) -> Vec<f32> {
    let mut out = Vec::new();
    for d in ordered(defs) {
        let v = values.and_then(|o| o.get(&d.key)).and_then(|v| value_of(d.kind, v)).unwrap_or(d.default);
        match d.kind {
            ParamKind::Color => {
                let c = v.map(|x| x.clamp(0.0, 1.0));
                out.extend([srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]), c[3]]);
            }
            _ => out.push(v[0]),
        }
    }
    out.resize(out.len().div_ceil(4).max(1) * 4, 0.0);
    out
}

/// The whole module for effect `code`, and the line in it where `code` starts
/// (0-based), to give errors at the effect's own lines.
pub fn module(code: &str) -> (String, usize) {
    let uses = BlurUses::of(code);
    let head = format!(
        "{}const FAST_BLUR_SRC: bool = {};\nconst FAST_BLUR_BG: bool = {};\n{}\n// ---- effect ----\n",
        params_struct(&params_of(code)),
        uses.src.is_some(),
        uses.bg.is_some(),
        PRELUDE
    );
    let offset = head.lines().count();
    (head + code, offset)
}

/// Which `@param` each of `blurSrc` and `blurBg` takes as its radius, where every
/// call of it in `code` passes the same number param (`P.key`): those the runner
/// blurs ahead of the effect ([`Blurred`]). `None` for one not called, or called
/// with any other radius, which then takes the prelude's 64-tap disk.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlurUses {
    pub src: Option<String>,
    pub bg: Option<String>,
}

impl BlurUses {
    pub fn of(code: &str) -> BlurUses {
        // The params are declared in comments; the calls are looked for outside them.
        let defs = params_of(code);
        let bare: String =
            code.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
        BlurUses { src: radius_param(&bare, "blurSrc", &defs), bg: radius_param(&bare, "blurBg", &defs) }
    }
}

/// The number param every call of `func` in `code` passes as its second argument,
/// if they all pass the same `P.key`.
fn radius_param(code: &str, func: &str, defs: &[ParamDef]) -> Option<String> {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut found: Option<String> = None;
    let mut rest = code;
    let mut at = 0;
    while let Some(i) = rest.find(func) {
        let start = at + i;
        at = start + func.len();
        rest = &code[at..];
        if code[..start].chars().next_back().is_some_and(ident) || rest.starts_with(ident) {
            continue;
        }
        // The arguments, up to the matching parenthesis.
        let args = rest.trim_start().strip_prefix('(')?;
        let (mut depth, mut comma, mut end) = (0i32, None, None);
        for (j, c) in args.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' if depth == 0 => {
                    end = Some(j);
                    break;
                }
                ')' | ']' => depth -= 1,
                ',' if depth == 0 && comma.is_none() => comma = Some(j),
                _ => {}
            }
        }
        let radius = args[comma? + 1..end?].trim();
        let key = radius.strip_prefix("P.").filter(|k| is_ident(k))?;
        if !defs.iter().any(|d| d.key == key && d.kind == ParamKind::Number) {
            return None;
        }
        if found.as_deref().is_some_and(|f| f != key) {
            return None;
        }
        found = Some(key.to_owned());
    }
    found
}

/// The golden-angle disk the prelude's fallback blur takes, `(x, y, weight)` in
/// units of the radius, the weights summing to 1 (its `DISK` table).
pub fn disk_taps() -> Vec<[f32; 3]> {
    let taps: Vec<[f32; 3]> = (0..64)
        .map(|i| {
            let fi = i as f32 + 0.5;
            let rr = (fi / 64.0).sqrt();
            let a = fi * 2.399_963_2;
            [a.cos() * rr, a.sin() * rr, (-rr * rr * 2.0).exp()]
        })
        .collect();
    let sum: f32 = taps.iter().map(|t| t[2]).sum();
    taps.into_iter().map(|[x, y, w]| [x, y, w / sum]).collect()
}

/// The disk's standard deviation along an axis, in units of its radius: the
/// Gaussian that blurs ahead of time takes the same, so it looks the same.
fn disk_sigma() -> f32 {
    let taps = disk_taps();
    let var: f32 = taps.iter().map(|[x, y, w]| w * (x * x + y * y) / 2.0).sum();
    var.sqrt()
}

/// The most a texture's side may be on the Pi 4.
const MAX_BLUR_SIDE: u32 = 4096;
/// The most tap pairs a blur pass takes (blur.wgsl's `taps`).
const MAX_PAIRS: usize = 8;

/// How a picture is blurred ahead of an effect, for a target `size` and a blur
/// `radius` (physical px): boxed down by `d` into `size` (`margin` clear texels
/// round it), then a Gaussian of sigma `sigma` texels across and down.
#[derive(Debug, Clone, PartialEq)]
struct BlurPlan {
    d: u32,
    size: (u32, u32),
    margin: u32,
    sigma: f32,
    /// Reads a side per output texel, boxing down.
    n: u32,
    /// The centre tap's weight, and the pairs either side: offset (texels), weight.
    center: f32,
    pairs: Vec<[f32; 2]>,
}

impl BlurPlan {
    fn new((w, h): (u32, u32), radius: f32) -> BlurPlan {
        let sigma_t = radius.max(0.0) * disk_sigma();
        // Box down as far as leaves a sigma of at least 1.2 texels to blur with.
        let mut d = 1u32;
        while d < 64 && (d * 2) as f32 * 1.2 <= sigma_t {
            d *= 2;
        }
        loop {
            // The box and the bilinear read back up blur by about d^2/12 and d^2/6;
            // at full size, read at the texels' centres, neither does.
            let df = d as f32;
            let sigma = (sigma_t * sigma_t - Self::spread(d)).max(0.0).sqrt() / df;
            let reach = ((sigma * 3.0).ceil() as usize).min(MAX_PAIRS * 2);
            let margin = reach as u32 + 2;
            let size = (w.div_ceil(d) + 2 * margin, h.div_ceil(d) + 2 * margin);
            if (size.0 > MAX_BLUR_SIDE || size.1 > MAX_BLUR_SIDE) && d < 1 << 12 {
                d *= 2;
                continue;
            }
            let g =
                |k: usize| if sigma > 0.0 { (-((k * k) as f32) / (2.0 * sigma * sigma)).exp() } else { 0.0 };
            let total = 1.0 + 2.0 * (1..=reach).map(g).sum::<f32>();
            let mut pairs = Vec::new();
            let mut k = 1;
            while k <= reach {
                let (a, b) = (g(k), if k < reach { g(k + 1) } else { 0.0 });
                pairs.push([(k as f32 * a + (k + 1) as f32 * b) / (a + b), (a + b) / total]);
                k += 2;
            }
            return BlurPlan { d, size, margin, sigma, n: d.min(4), center: 1.0 / total, pairs };
        }
    }

    /// How much boxing down by `d` and reading back up blur, a variance in px^2.
    fn spread(d: u32) -> f32 {
        if d == 1 { 0.0 } else { (d * d) as f32 / 4.0 }
    }

    /// The blurred picture's uv for target uv t: (t - xy) * zw, as `blurMap` holds it.
    fn map(&self, (w, h): (u32, u32)) -> [f32; 4] {
        let m = (self.margin * self.d) as f32;
        let d = self.d as f32;
        [
            -m / w as f32,
            -m / h as f32,
            w as f32 / (self.size.0 as f32 * d),
            h as f32 / (self.size.1 as f32 * d),
        ]
    }

    /// The three passes' uniforms (blur.wgsl's `Pass`): boxing down, across, down.
    fn passes(&self, (w, h): (u32, u32), src_uv: [f32; 4]) -> [PassUniform; 3] {
        let m = (self.margin * self.d) as f32;
        let d = self.d as f32;
        let mut taps = [[0.0f32; 4]; MAX_PAIRS];
        for (t, p) in taps.iter_mut().zip(&self.pairs) {
            *t = [p[0], p[1], 0.0, 0.0];
        }
        let prep = PassUniform {
            map: [-m, -m, self.size.0 as f32 * d, self.size.1 as f32 * d],
            box_: [1.0 / w as f32, 1.0 / h as f32, d, self.n as f32],
            src_uv,
            dir: [0.0; 4],
            taps: [[0.0; 4]; MAX_PAIRS],
        };
        let dir =
            |x: f32, y: f32| PassUniform { dir: [x, y, self.center, self.pairs.len() as f32], taps, ..prep };
        [prep, dir(1.0 / self.size.0 as f32, 0.0), dir(0.0, 1.0 / self.size.1 as f32)]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PassUniform {
    map: [f32; 4],
    box_: [f32; 4],
    src_uv: [f32; 4],
    dir: [f32; 4],
    taps: [[f32; 4]; MAX_PAIRS],
}

/// The value of number param `key` in `values` (an object, by key), or its default.
fn number_param(code: &str, values: &Value, key: &str) -> f32 {
    let Some(d) = params_of(code).into_iter().find(|d| d.key == key) else { return 0.0 };
    values.get(key).and_then(|v| value_of(d.kind, v)).unwrap_or(d.default)[0]
}

/// What a shader node draws this frame (see [`crate::draw`]), with its pictures
/// filled in by the desktop.
#[derive(Debug, Clone)]
pub struct ShaderSpec {
    pub node: NodeId,
    /// The effect's code (see [`EFFECTS`]).
    pub code: &'static str,
    /// The `@param` values, by key.
    pub params: Value,
    /// The source picture's blob, and its pixels once decoded.
    pub source: String,
    pub source_px: Option<Arc<Image>>,
    /// What's beneath (`backdrop`): the source's when not given.
    pub backdrop: Option<String>,
    pub backdrop_px: Option<Arc<Image>>,
    /// What `progress()` returns.
    pub progress: f32,
    /// What `seconds()` returns: 0 unless the node animates.
    pub seconds: f32,
    /// Room round the picture, logical px.
    pub padding: f32,
    /// The pointer over it, as Shader Lab's `lab.mouse` and `lab.click`.
    pub mouse: [f32; 4],
    pub click: [f32; 4],
}

impl ShaderSpec {
    /// The pixels of what's beneath: the backdrop's, or the source's.
    fn backdrop_pixels(&self) -> Option<&Arc<Image>> {
        if self.backdrop.is_some() { self.backdrop_px.as_ref() } else { self.source_px.as_ref() }
    }
}

/// Pixels compare by which they are, not by every byte.
fn same_pixels(a: &Option<Arc<Image>>, b: &Option<Arc<Image>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl PartialEq for ShaderSpec {
    fn eq(&self, o: &Self) -> bool {
        self.node == o.node
            && std::ptr::eq(self.code, o.code)
            && self.params == o.params
            && self.source == o.source
            && same_pixels(&self.source_px, &o.source_px)
            && self.backdrop == o.backdrop
            && same_pixels(&self.backdrop_px, &o.backdrop_px)
            && self.progress == o.progress
            && self.seconds == o.seconds
            && self.padding == o.padding
            && self.mouse == o.mouse
            && self.click == o.click
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    viewport: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    rect: [f32; 4],
    uv: [f32; 4],
    params: [f32; 4],
    content: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LabUniform {
    mouse: [f32; 4],
    click: [f32; 4],
    rest: [[f32; 4]; 3],
}

/// The bytes the layer and lab uniforms get for `spec` in a target `size`
/// physical pixels, at `scale` of them to a logical one.
fn uniforms(spec: &ShaderSpec, (w, h): (u32, u32), scale: f32) -> (LayerUniform, LabUniform) {
    let (w, h) = (w as f32, h as f32);
    // The picture's rect inside the padding, in target uv: at least a pixel.
    let pad = (spec.padding.max(0.0) * scale).min((w - 1.0) / 2.0).min((h - 1.0) / 2.0).max(0.0);
    let (x0, y0) = (pad / w, pad / h);
    let (cw, ch) = (1.0 - 2.0 * x0, 1.0 - 2.0 * y0);
    let layer = LayerUniform {
        rect: [0.0, 0.0, w, h],
        uv: [-x0 / cw, -y0 / ch, 1.0 / cw, 1.0 / ch],
        params: [1.0, spec.progress, scale, spec.seconds],
        content: [x0, y0, 1.0 - x0, 1.0 - y0],
    };
    (layer, LabUniform { mouse: spec.mouse, click: spec.click, rest: [[0.0; 4]; 3] })
}

/// A picture uploaded for effects to sample.
struct Picture {
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    size: (u32, u32),
    used: bool,
}

/// What a [`Blurred`] was made from: when any of it changes, it's made again.
#[derive(Debug, Clone, PartialEq)]
struct BlurKey {
    blob: String,
    size: (u32, u32),
    scale: f32,
    padding: f32,
    radius: f32,
}

/// A picture blurred ahead of a node's effect (blur.wgsl), for blurSrc or blurBg:
/// boxed down into `a`, blurred across into `b` and down into `a` again.
struct Blurred {
    key: BlurKey,
    plan: BlurPlan,
    a: wgpu::TextureView,
    b: wgpu::TextureView,
    uniforms: [wgpu::Buffer; 3],
    /// The passes across and down; the box's group is made with its picture.
    across: wgpu::BindGroup,
    down: wgpu::BindGroup,
}

/// One node's texture and uniforms.
struct Target {
    view: wgpu::TextureView,
    size: (u32, u32),
    globals: wgpu::Buffer,
    layer: wgpu::Buffer,
    params: wgpu::Buffer,
    lab: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    uniform_group: wgpu::BindGroup,
    /// The pictures blurred ahead of the effect, for blurSrc and blurBg.
    blur_src: Option<Blurred>,
    blur_bg: Option<Blurred>,
    /// Where they are in the effect's uv (the prelude's `blurMap`).
    blur_map: wgpu::Buffer,
    /// What's beneath and the blurs (group 3), and the backdrop it was made with;
    /// `None` when a blur has new textures.
    under_group: Option<(String, wgpu::BindGroup)>,
    /// What it was last rendered with, so an unchanged node isn't rendered again.
    last: Option<(ShaderSpec, f32)>,
    used: bool,
}

/// Renders shader nodes' effects into textures of their own. Kept by the
/// [`crate::render::Renderer`].
pub struct ShaderRunner {
    globals_layout: wgpu::BindGroupLayout,
    picture_layout: wgpu::BindGroupLayout,
    uniform_layout: wgpu::BindGroupLayout,
    under_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    /// The blur passes (blur.wgsl) and what they bind.
    blur_layout: wgpu::BindGroupLayout,
    prep_src: wgpu::RenderPipeline,
    prep_bg: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    /// Bound for a blur an effect doesn't take.
    no_blur: wgpu::TextureView,
    /// By the hash of their code; `None` for code wgpu wouldn't take. With which
    /// blurs the effect takes ahead of time.
    pipelines: HashMap<u64, (Option<wgpu::RenderPipeline>, BlurUses)>,
    pictures: HashMap<String, Picture>,
    targets: HashMap<NodeId, Target>,
}

fn code_hash(code: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut h);
    h.finish()
}

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

/// What the blurs are kept in: premultiplied, in linear light as the pictures are.
const BLUR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl ShaderRunner {
    pub fn new(device: &wgpu::Device) -> ShaderRunner {
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader globals"),
            entries: &[uniform_entry(0)],
        });
        let picture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader picture"),
            entries: &[texture_entry(0), sampler_entry(1)],
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader uniforms"),
            entries: &[uniform_entry(0), uniform_entry(1), uniform_entry(2)],
        });
        // What's beneath, then the blurs made ahead of the effect and where they are.
        let under_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader under"),
            entries: &[
                texture_entry(0),
                sampler_entry(1),
                texture_entry(2),
                texture_entry(3),
                uniform_entry(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shader"),
            bind_group_layouts: &[
                Some(&globals_layout),
                Some(&picture_layout),
                Some(&uniform_layout),
                Some(&under_layout),
            ],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shader picture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shader blur"),
            entries: &[texture_entry(0), sampler_entry(1), uniform_entry(2)],
        });
        let blur_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shader blur"),
            bind_group_layouts: &[Some(&blur_layout)],
            immediate_size: 0,
        });
        let blur_module = gpu_work::shader(
            device,
            wgpu::ShaderModuleDescriptor {
                label: Some("shader blur"),
                source: wgpu::ShaderSource::Wgsl(include_str!("blur.wgsl").into()),
            },
        );
        let blur_pipeline = |entry: &str| {
            gpu_work::pipeline(
                device,
                &wgpu::RenderPipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&blur_pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &blur_module,
                        entry_point: Some("vs"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &blur_module,
                        entry_point: Some(entry),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: BLUR_FORMAT,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                        compilation_options: Default::default(),
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                },
            )
        };
        let (prep_src, prep_bg, blur) =
            (blur_pipeline("prep_src"), blur_pipeline("prep_bg"), blur_pipeline("blur"));
        // Textures start cleared, so this one is clear without an upload.
        let no_blur = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("shader no blur"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BLUR_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
        ShaderRunner {
            globals_layout,
            picture_layout,
            uniform_layout,
            under_layout,
            pipeline_layout,
            sampler,
            blur_layout,
            prep_src,
            prep_bg,
            blur,
            no_blur,
            pipelines: HashMap::new(),
            pictures: HashMap::new(),
            targets: HashMap::new(),
        }
    }

    /// The bytes of the pictures uploaded for effects to sample.
    pub fn picture_bytes(&self) -> u64 {
        self.pictures.values().map(|p| rgba_bytes(p.size)).sum()
    }

    /// The bytes of the nodes' own textures, and of the pictures blurred for them.
    pub fn target_bytes(&self) -> u64 {
        let blurred = |b: &Option<Blurred>| b.as_ref().map_or(0, |b| 2 * rgba_bytes(b.plan.size));
        self.targets.values().map(|t| rgba_bytes(t.size) + blurred(&t.blur_src) + blurred(&t.blur_bg)).sum()
    }

    /// Start a frame: what isn't run or kept before [`ShaderRunner::end_frame`] goes.
    pub fn begin_frame(&mut self) {
        self.pictures.values_mut().for_each(|p| p.used = false);
        self.targets.values_mut().for_each(|t| t.used = false);
    }

    pub fn end_frame(&mut self) {
        self.targets.retain(|_, t| t.used);
        self.pictures.retain(|_, p| p.used);
    }

    /// Keep node `node`'s texture, and the pictures it samples, through a frame
    /// that doesn't draw it.
    pub fn keep(&mut self, spec: &ShaderSpec) {
        if let Some(t) = self.targets.get_mut(&spec.node) {
            t.used = true;
        }
        for blob in [Some(&spec.source), spec.backdrop.as_ref()].into_iter().flatten() {
            if let Some(p) = self.pictures.get_mut(blob) {
                p.used = true;
            }
        }
    }

    fn pipeline(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        code: &str,
    ) -> Option<&wgpu::RenderPipeline> {
        let key = code_hash(code);
        if !self.pipelines.contains_key(&key) {
            let uses = BlurUses::of(code);
            let made = {
                {
                    let (source, _) = module(code);
                    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                    let shader = gpu_work::shader(
                        device,
                        wgpu::ShaderModuleDescriptor {
                            label: Some("shader node"),
                            source: wgpu::ShaderSource::Wgsl(source.into()),
                        },
                    );
                    let target =
                        wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL };
                    let pipeline = gpu_work::pipeline(
                        device,
                        &wgpu::RenderPipelineDescriptor {
                            label: Some("shader node"),
                            layout: Some(&self.pipeline_layout),
                            vertex: wgpu::VertexState {
                                module: &shader,
                                entry_point: Some("vs"),
                                buffers: &[],
                                compilation_options: Default::default(),
                            },
                            fragment: Some(wgpu::FragmentState {
                                module: &shader,
                                entry_point: Some("fs"),
                                targets: &[Some(target)],
                                compilation_options: Default::default(),
                            }),
                            primitive: wgpu::PrimitiveState::default(),
                            depth_stencil: None,
                            multisample: wgpu::MultisampleState::default(),
                            multiview_mask: None,
                            cache: None,
                        },
                    );
                    match pollster::block_on(scope.pop()) {
                        Some(e) => {
                            log::warn!("shader: wgpu refused an effect: {e}");
                            None
                        }
                        None => Some(pipeline),
                    }
                }
            };
            self.pipelines.insert(key, (made, uses));
        }
        self.pipelines.get(&key).and_then(|(p, _)| p.as_ref())
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, blob: &str, img: &Image) {
        if let Some(p) = self.pictures.get_mut(blob)
            && p.size == (img.width, img.height)
        {
            p.used = true;
            return;
        }
        let size = wgpu::Extent3d { width: img.width, height: img.height, depth_or_array_layers: 1 };
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("shader picture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
        );
        gpu_work::write_texture(
            queue,
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &img.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * img.width),
                rows_per_image: Some(img.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shader picture"),
            layout: &self.picture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        self.pictures
            .insert(blob.to_owned(), Picture { view, bind_group, size: (img.width, img.height), used: true });
    }

    fn target_entry(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }
    }

    fn target(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, node: NodeId, size: (u32, u32)) {
        if self.targets.get(&node).is_some_and(|t| t.size == size) {
            return;
        }
        let texture = gpu_work::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("shader node"),
                size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
        );
        let buffer = |label: &str, size: usize| {
            gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some(label),
                    size: size as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            )
        };
        let globals = buffer("shader globals", std::mem::size_of::<Globals>());
        let layer = buffer("shader layer", std::mem::size_of::<LayerUniform>());
        let params = buffer("shader params", MAX_PARAMS * 16);
        let lab = buffer("shader lab", std::mem::size_of::<LabUniform>());
        let blur_map = buffer("shader blur map", 32);
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shader globals"),
            layout: &self.globals_layout,
            entries: &[Self::target_entry(0, &globals)],
        });
        let uniform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shader uniforms"),
            layout: &self.uniform_layout,
            entries: &[
                Self::target_entry(0, &layer),
                Self::target_entry(1, &params),
                Self::target_entry(2, &lab),
            ],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let t = Target {
            view,
            size,
            globals,
            layer,
            params,
            lab,
            globals_group,
            uniform_group,
            blur_src: None,
            blur_bg: None,
            blur_map,
            under_group: None,
            last: None,
            used: true,
        };
        self.targets.insert(node, t);
    }

    /// Render `spec` into its node's texture, `size` physical pixels (clamped to
    /// what a texture may be), at `scale`, unless it already holds just that, and
    /// return the texture. `None` while its pictures aren't decoded, or if its
    /// effect won't compile.
    pub fn run(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        spec: &ShaderSpec,
        size: (u32, u32),
        scale: f32,
    ) -> Option<wgpu::TextureView> {
        let size = (size.0.clamp(1, MAX_SIDE), size.1.clamp(1, MAX_SIDE));
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let source = spec.source_px.clone()?;
        let under = spec.backdrop_pixels()?.clone();
        let under_key = spec.backdrop.clone().unwrap_or_else(|| spec.source.clone());
        self.pipeline(device, format, spec.code)?;
        self.upload(device, queue, &spec.source, &source);
        self.upload(device, queue, &under_key, &under);
        self.target(device, format, spec.node, size);
        let target = self.targets.get(&spec.node)?;
        if target.last.as_ref().is_some_and(|(s, k)| s == spec && *k == scale) {
            let view = target.view.clone();
            self.targets.get_mut(&spec.node)?.used = true;
            return Some(view);
        }
        let (layer, lab) = uniforms(spec, size, scale);
        let globals = Globals { viewport: [size.0 as f32, size.1 as f32], _pad: [0.0; 2] };
        let params = pack(&params_of(spec.code), Some(&spec.params));
        gpu_work::write_buffer(queue, &target.globals, 0, bytemuck::bytes_of(&globals));
        gpu_work::write_buffer(queue, &target.layer, 0, bytemuck::bytes_of(&layer));
        gpu_work::write_buffer(queue, &target.params, 0, bytemuck::cast_slice(&params));
        gpu_work::write_buffer(queue, &target.lab, 0, bytemuck::bytes_of(&lab));
        let (pipeline, uses) = self.pipelines.get(&code_hash(spec.code))?;
        let pipeline = pipeline.as_ref()?;
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("shader node") });

        // The blurs the effect takes ahead of time, made again when what they blur
        // or how much changes: the source (in the node's uv, padding and all) and
        // what's beneath.
        let target = self.targets.get_mut(&spec.node)?;
        let mut fresh = false;
        for (which, param, blob) in [(0, &uses.src, &spec.source), (1, &uses.bg, &under_key)] {
            let slot = if which == 0 { &mut target.blur_src } else { &mut target.blur_bg };
            let radius = param.as_deref().map_or(0.0, |k| number_param(spec.code, &spec.params, k));
            if radius <= 0.0 {
                // The prelude reads the picture itself.
                fresh |= slot.take().is_some();
                continue;
            }
            let key = BlurKey { blob: blob.clone(), size, scale, padding: spec.padding, radius };
            if slot.as_ref().is_some_and(|b| b.key == key) {
                continue;
            }
            let plan = BlurPlan::new(size, radius * scale);
            match slot {
                Some(b) if b.plan.size == plan.size => {
                    b.key = key;
                    b.plan = plan;
                }
                _ => {
                    *slot = Some(Blurred::new(device, &self.blur_layout, &self.sampler, key, plan));
                    fresh = true;
                }
            }
            let b = slot.as_ref()?;
            let from = if which == 0 { layer.uv } else { [0.0, 0.0, 1.0, 1.0] };
            let passes = b.plan.passes(size, from);
            for (buffer, p) in b.uniforms.iter().zip(&passes) {
                gpu_work::write_buffer(queue, buffer, 0, bytemuck::bytes_of(p));
            }
            let boxing = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shader blur box"),
                layout: &self.blur_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.pictures[&b.key.blob].view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    Self::target_entry(2, &b.uniforms[0]),
                ],
            });
            let prep = if which == 0 { &self.prep_src } else { &self.prep_bg };
            blur_pass(&mut encoder, &b.a, prep, &boxing);
            blur_pass(&mut encoder, &b.b, &self.blur, &b.across);
            blur_pass(&mut encoder, &b.a, &self.blur, &b.down);
        }
        let map = |b: &Option<Blurred>| b.as_ref().map_or([0.0; 4], |b| b.plan.map(size));
        let blur_map = [map(&target.blur_src), map(&target.blur_bg)];
        gpu_work::write_buffer(queue, &target.blur_map, 0, bytemuck::cast_slice(&blur_map));
        if fresh || target.under_group.as_ref().is_none_or(|(k, _)| *k != under_key) {
            let view = |b: &Option<Blurred>| b.as_ref().map_or(self.no_blur.clone(), |b| b.a.clone());
            let (src_view, bg_view) = (view(&target.blur_src), view(&target.blur_bg));
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shader under"),
                layout: &self.under_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&self.pictures[&under_key].view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(&bg_view),
                    },
                    Self::target_entry(4, &target.blur_map),
                ],
            });
            target.under_group = Some((under_key.clone(), group));
        }
        let under_group = &target.under_group.as_ref()?.1;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shader node"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &target.globals_group, &[]);
            pass.set_bind_group(1, &self.pictures[&spec.source].bind_group, &[]);
            pass.set_bind_group(2, &target.uniform_group, &[]);
            pass.set_bind_group(3, under_group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu_work::submit(queue, Some(encoder));
        let target = self.targets.get_mut(&spec.node)?;
        target.last = Some((spec.clone(), scale));
        target.used = true;
        Some(target.view.clone())
    }
}

impl Blurred {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        key: BlurKey,
        plan: BlurPlan,
    ) -> Blurred {
        let texture = || {
            gpu_work::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: Some("shader blur"),
                    size: wgpu::Extent3d {
                        width: plan.size.0,
                        height: plan.size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: BLUR_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
            )
            .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let (a, b) = (texture(), texture());
        let uniforms = [0, 1, 2].map(|_| {
            gpu_work::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some("shader blur pass"),
                    size: std::mem::size_of::<PassUniform>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                },
            )
        });
        let group = |input: &wgpu::TextureView, uniform: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("shader blur"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(input) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() },
                ],
            })
        };
        let (across, down) = (group(&a, &uniforms[1]), group(&b, &uniforms[2]));
        Blurred { key, plan, a, b, uniforms, across, down }
    }
}

/// One full-target pass of a blur pipeline into `view`.
fn blur_pass(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("shader blur"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, group, &[]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHADOW: &str = r#"// @name Drop shadow
// @param offset_y f32 -60 60 0.5 16 "Offset Y (px)"
// @param inset bool 1 "Inset"
// @param color color #ff0000 0.5 "Color"
// @param color f32 0 1 0.1 0.2 "Again"
// @param 9bad f32 0 1 0.1 0.2 "Not a name"
fn effect(uv: vec2f) -> vec4f { return src(uv) * P.offset_y * P.color.a; }
"#;

    #[test]
    fn params_are_read_from_the_comment_lines_as_shader_lab_reads_them() {
        let defs = params_of(SHADOW);
        let keys: Vec<&str> = defs.iter().map(|d| d.key.as_str()).collect();
        assert_eq!(keys, ["offset_y", "inset", "color"], "a repeated key and a bad name are left out");
        assert_eq!(defs[0].default[0], 16.0);
        assert_eq!(defs[1].default[0], 1.0);
        assert_eq!(defs[2].default, [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(
            params_struct(&defs),
            "struct Params {\n  color: vec4f,\n  offset_y: f32,\n  inset: f32,\n};\n"
        );
        assert_eq!(params_struct(&[]), "struct Params {\n  _unused: vec4f,\n};\n");
    }

    #[test]
    fn values_are_packed_colours_first_and_in_linear_light() {
        let defs = params_of(SHADOW);
        assert_eq!(pack(&defs, None), [1.0, 0.0, 0.0, 0.5, 16.0, 1.0, 0.0, 0.0]);
        let packed = pack(&defs, Some(&json!({"offset_y": 4, "inset": false, "color": "#808080"})));
        assert!((packed[0] - 0.2158).abs() < 1e-3, "sRGB 128 is about 0.216 linear: {}", packed[0]);
        assert_eq!(packed[3], 1.0, "a colour without alpha is opaque");
        assert_eq!(&packed[4..6], [4.0, 0.0]);
        let packed = pack(&defs, Some(&json!({"color": [1, 1, 1, 0.25], "offset_y": "nope"})));
        assert_eq!(&packed[..5], [1.0, 1.0, 1.0, 0.25, 16.0], "a value of the wrong kind is the default");
        assert_eq!(pack(&[], None), [0.0; 4]);
    }

    /// Whether effect `code` compiles: why not if it doesn't, at its own line numbers.
    fn check(code: &str) -> Result<(), String> {
        // (The prelude calls it, so without it nothing else would make sense.)
        if !code
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| w == ["fn", "effect"])
        {
            return Err("there's no `fn effect(uv: vec2f) -> vec4f`".into());
        }
        let (source, offset) = module(code);
        let at = |loc: Option<naga::SourceLocation>| match loc {
            Some(l) if l.line_number as usize > offset => {
                format!("line {}:{}: ", l.line_number as usize - offset, l.line_position)
            }
            Some(_) => "in the prelude: ".to_owned(),
            None => String::new(),
        };
        let parsed = naga::front::wgsl::parse_str(&source)
            .map_err(|e| format!("{}{}", at(e.location(&source)), e.message()))?;
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
            .validate(&parsed)
            .map_err(|e| {
                let loc = e.spans().next().map(|(span, _)| span.location(&source));
                let mut msg = e.as_inner().to_string();
                let mut cause = std::error::Error::source(e.as_inner());
                while let Some(c) = cause {
                    msg.push_str(": ");
                    msg.push_str(&c.to_string());
                    cause = c.source();
                }
                format!("{}{msg}", at(loc))
            })?;
        Ok(())
    }

    #[test]
    fn errors_are_given_at_the_effects_own_lines() {
        assert_eq!(check(SHADOW), Ok(()));
        assert_eq!(effect("frosted"), Some(include_str!("effects/frosted.wgsl")));
        assert_eq!(effect("nope"), None);
        let e = check(
            "// @param a f32 0 1 0.1 0.5 \"A\"\nfn effect(uv: vec2f) -> vec4f {\n  return nope(uv);\n}\n",
        )
        .unwrap_err();
        assert!(e.starts_with("line 3:"), "{e}");
        assert!(e.contains("nope"), "{e}");
        let e = check("fn effect(uv: vec2f) -> vec4f { return vec4f(P.missing); }").unwrap_err();
        assert!(e.starts_with("line 1:"), "{e}");
        assert!(check("fn other() {}").unwrap_err().contains("fn effect"));
    }

    fn spec(code: &'static str, padding: f32, pixels: Option<Arc<Image>>) -> ShaderSpec {
        ShaderSpec {
            node: 1,
            code,
            params: Value::Null,
            source: "ab".repeat(32),
            source_px: pixels,
            backdrop: None,
            backdrop_px: None,
            progress: 0.25,
            seconds: 3.0,
            padding,
            mouse: [0.5; 4],
            click: [0.0; 4],
        }
    }

    #[test]
    fn every_shader_lab_effect_compiles() {
        assert_eq!(EFFECTS.len(), 26);
        for (name, code) in EFFECTS.iter().chain(DESKTOP_EFFECTS) {
            assert_eq!(check(code), Ok(()), "{name}");
        }
    }

    /// A shader node over a 2x2 picture (red, green / blue, clear), drawn at 40x40
    /// with `padding` round it, on black.
    fn draw(code: &'static str, padding: f32) -> Option<crate::headless::Image> {
        let rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0];
        let pixels = Arc::new(Image { width: 2, height: 2, rgba });
        let rect = crate::scene::Rect { x: 0.0, y: 0.0, w: 40.0, h: 40.0 };
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            node: 1,
            blob: "shader:1".into(),
            pixels: None,
            shared: None,
            rect,
            clip: rect,
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: Some(Arc::new(spec(code, padding, Some(pixels)))),
            group: None,
        });
        let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
        match crate::headless::render(&list, 40, 40, 1.0) {
            Ok(img) => Some(img),
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn an_effect_is_drawn_over_its_picture() {
        let Some(img) = draw("fn effect(uv: vec2f) -> vec4f { return src(uv); }", 0.0) else { return };
        assert_eq!(img.pixel(5, 5), [255, 0, 0, 255], "the picture, top left");
        assert_eq!(img.pixel(35, 5), [0, 255, 0, 255], "top right");
        assert_eq!(img.pixel(5, 35), [0, 0, 255, 255], "bottom left");
        assert_eq!(img.pixel(35, 35), [0, 0, 0, 255], "a clear pixel shows what's beneath");
        let Some(img) = draw(
            "// @param amount f32 0 1 0.01 1 \"Amount\"\nfn effect(uv: vec2f) -> vec4f { let c = src(uv); return vec4f((1.0 - c.rgb) * c.a * P.amount, c.a); }",
            0.0,
        ) else {
            return;
        };
        assert_eq!(img.pixel(5, 5), [0, 255, 255, 255], "inverted");
        let Some(img) = draw("fn effect(uv: vec2f) -> vec4f { return src(uv); }", 10.0) else { return };
        assert_eq!(img.pixel(3, 3), [0, 0, 0, 255], "the padding is clear");
        assert_eq!(img.pixel(13, 13), [255, 0, 0, 255], "the picture inside it");
        assert_eq!(img.pixel(26, 13), [0, 255, 0, 255]);
    }

    #[test]
    fn every_shader_lab_effect_draws() {
        for (name, code) in EFFECTS {
            let Some(img) = draw(code, 8.0) else { return };
            assert!(img.pixels.chunks(4).any(|p| p != [0, 0, 0, 255]), "{name} drew something");
        }
    }

    /// The globe effect at 80x80 over a day map whose western half is red and
    /// eastern half green, and night lights all blue, lit by a sun overhead at
    /// (0, `sun_lon`) and seen from (0, 0).
    fn globe_layer(sun_lon: f32) -> crate::scene::Layer {
        let (red, green) = ([255, 0, 0, 255], [0, 255, 0, 255]);
        let row = [[red; 4], [green; 4]].concat();
        let day = Arc::new(Image { width: 8, height: 2, rgba: [row.clone(), row].concat().concat() });
        let night = Arc::new(Image { width: 1, height: 1, rgba: vec![0, 0, 160, 255] });
        let rect = crate::scene::Rect { x: 0.0, y: 0.0, w: 80.0, h: 80.0 };
        let mut spec = spec(effect("globe").expect("the globe"), 0.0, Some(day));
        spec.backdrop = Some("cd".repeat(32));
        spec.backdrop_px = Some(night);
        spec.params = serde_json::json!({
            "sun_lat": 0.0, "sun_lon": sun_lon, "view_lat": 0.0, "view_lon": 0.0,
            "size": 0.9, "space": "#000000",
        });
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            node: 1,
            blob: "shader:1".into(),
            pixels: None,
            shared: None,
            rect,
            clip: rect,
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: Some(Arc::new(spec)),
            group: None,
        });
        layer
    }

    /// [`globe_layer`] drawn, or `None` without a GPU.
    fn globe(sun_lon: f32) -> Option<crate::headless::Image> {
        let layers = vec![globe_layer(sun_lon)];
        let list = crate::scene::DrawList { layers, ..Default::default() };
        match crate::headless::render(&list, 80, 80, 1.0) {
            Ok(img) => Some(img),
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn the_globe_is_lit_on_the_suns_side_and_shows_lights_on_the_other() {
        // The sun over 90 E: the eastern half (on the right) is day, green, and
        // the western half night, blue lights.
        let Some(img) = globe(90.0) else { return };
        let [r, g, b, _] = img.pixel(60, 40);
        assert!(g > 150 && r < 30 && b < 30, "the day side, east: {:?}", img.pixel(60, 40));
        let [r, g, b, _] = img.pixel(20, 40);
        assert!(b > 150 && r < 30 && g < 30, "the night side, west: {:?}", img.pixel(20, 40));
        assert_eq!(img.pixel(1, 1), [0, 0, 0, 255], "space round it");
        // The sun over 90 W: day in the west, red, and night in the east.
        let Some(img) = globe(-90.0) else { return };
        let [r, g, b, _] = img.pixel(20, 40);
        assert!(r > 150 && g < 30 && b < 30, "the day side, west: {:?}", img.pixel(20, 40));
        let [r, g, b, _] = img.pixel(60, 40);
        assert!(b > 150 && r < 30 && g < 30, "the night side, east: {:?}", img.pixel(60, 40));
    }

    /// On the background plane, step after step with frames between that leave it
    /// out, the globe looks as it does drawn with the frame.
    #[test]
    fn the_globe_on_the_background_plane_looks_as_it_does_in_the_frame() {
        use crate::bg_plane::{PlaneBackground, leave_out};
        use crate::scene::{DrawList, Layer, Rect, Rgba};
        let screen = Rect { x: 0.0, y: 0.0, w: 80.0, h: 80.0 };
        let full = |sun: f32| {
            let mut list = DrawList::default();
            for (key, rect, color) in [
                (9, screen, Rgba([2, 4, 10, 255])),
                (7, Rect { x: 10.0, y: 30.0, w: 20.0, h: 20.0 }, Rgba([200, 200, 200, 255])),
            ] {
                let quad = crate::scene::QuadItem {
                    rect,
                    color,
                    border_color: Rgba::TRANSPARENT,
                    border_width: 0.0,
                    radius: 0.0,
                    clip: screen,
                    gradient: None,
                    blur: 0.0,
                    border_gradient: None,
                    square: 0,
                    inset: None,
                    corners: None,
                    dash: crate::scene::Dash::Solid,
                };
                list.layers.push(Layer { key: (key, 0), quads: vec![quad], ..Layer::default() });
            }
            list.layers.insert(1, Layer { key: (1, 0), ..globe_layer(sun) });
            list
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let Ok(mut target) = crate::headless::Offscreen::new(80, 80, format) else {
            return eprintln!("no GPU adapter: skipped");
        };
        let mut draw = |list: &DrawList, transparent: bool, hold: Vec<Layer>| {
            target.set_transparent_backdrop(transparent);
            target.hold(hold);
            let mut pixels = Vec::new();
            target.render(list, 1.0, Rgba::BLACK, None, |r| pixels.extend_from_slice(r)).unwrap();
            pixels
        };
        for sun in [90.0, -90.0, 0.0] {
            let list = full(sun);
            let want = draw(&list, false, vec![]);
            let bg = PlaneBackground::of(&list, (80, 80), 1.0, Some(1)).expect("the plane holds it");
            let mut rest = list.clone();
            leave_out(&mut rest, Some(1));
            let frame = draw(&rest, true, bg.list().layers);
            let plane = draw(&bg.list(), false, bg.list().layers);
            assert_eq!(frame[3], 0, "the frame is clear where the background shows");
            for (i, w) in want.chunks(4).enumerate() {
                let (f, p) = (&frame[i * 4..][..4], &plane[i * 4..][..4]);
                let shown = if f[3] == 0 { p } else { f };
                assert_eq!(shown, w, "sun over {sun}, pixel {}, {}", i % 80, i / 80);
            }
        }
    }

    /// GLOBE_MAPS=dir (with day.jpg and night.jpg, as tools/install-globe-imagery
    /// keeps them in target/globe) and GLOBE_SHOT=file.png: the globe at 1720x720
    /// on 2026-12-20 at 17:00 UTC, seen from Pacific time, to look at. Optionally
    /// GLOBE_AT, seconds after 1970.
    #[test]
    #[ignore = "needs the globe's maps; writes a picture"]
    fn globe_shot() {
        let (Ok(dir), Ok(out)) = (std::env::var("GLOBE_MAPS"), std::env::var("GLOBE_SHOT")) else { return };
        let load = |f: &str| crate::image::decode(&std::fs::read(format!("{dir}/{f}")).unwrap()).unwrap();
        let at = std::env::var("GLOBE_AT").ok().and_then(|s| s.parse().ok()).unwrap_or(1_797_786_000);
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
        let bg =
            crate::background::Background::Globe { day: "0".repeat(64), night: "1".repeat(64), view: None };
        let (w, h) = (1720, 720);
        let rect = crate::scene::Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let mut spec = spec(effect("globe").unwrap(), 0.0, Some(load("day.jpg")));
        spec.backdrop = Some("cd".repeat(32));
        spec.backdrop_px = Some(load("night.jpg"));
        // Seen from GLOBE_HOME ("lat,lon"), or else from Pacific time's offset.
        let home = std::env::var("GLOBE_HOME").ok().and_then(|s| {
            let (a, b) = s.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        });
        let home = crate::background::Home { place: home, zone_city: None, utc_offset: -8 * 3600 };
        spec.params = bg.globe_params(at, home).unwrap();
        // The whole picture, not just the globe's square, as the desktop shows it.
        spec.params["size"] = serde_json::json!(0.84);
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            node: 1,
            blob: "shader:1".into(),
            pixels: None,
            shared: None,
            rect,
            clip: rect,
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: Some(Arc::new(spec)),
            group: None,
        });
        let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
        let img = crate::headless::render(&list, w, h, 1.0).unwrap();
        img.save_png(std::path::Path::new(&out)).unwrap();
    }

    #[test]
    fn the_preludes_disk_table_is_the_formula() {
        let start = PRELUDE.find("const DISK").expect("the table");
        let body = &PRELUDE[start..PRELUDE[start..].find(");").unwrap() + start];
        let nums: Vec<f32> = body
            .replace("vec3f", "")
            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .filter_map(|t| t.parse().ok())
            .collect();
        // "array<vec3f, 64>" gives the first number, 64; then x, y, weight each.
        let taps = disk_taps();
        assert_eq!(nums.len(), 1 + 64 * 3);
        for (i, t) in taps.iter().enumerate() {
            for k in 0..3 {
                assert!(
                    (nums[1 + i * 3 + k] - t[k]).abs() < 1e-5,
                    "tap {i}: {:?} against {t:?}",
                    &nums[1 + i * 3..][..3]
                );
            }
        }
        // The disk is a Gaussian of sigma half the radius, cut at the radius: an
        // axis' deviation comes out a little under half.
        assert!((disk_sigma() - 0.4145).abs() < 0.002, "{}", disk_sigma());
    }

    #[test]
    fn blurs_with_one_param_as_radius_are_made_ahead() {
        let uses = |code: &str| BlurUses::of(code);
        for name in ["blur", "bloom"] {
            assert_eq!(uses(effect(name).unwrap()).src.as_deref(), Some("radius"), "{name}");
        }
        for name in ["frosted", "liquid_glass"] {
            assert_eq!(
                uses(effect(name).unwrap()),
                BlurUses { src: None, bg: Some("blur".into()) },
                "{name}"
            );
        }
        let head =
            "// @param r f32 0 40 1 6 \"R\"\n// @param s f32 0 40 1 6 \"S\"\n// @param on bool 1 \"On\"\n";
        let fx = |body: &str| uses(&format!("{head}fn effect(uv: vec2f) -> vec4f {{ {body} }}"));
        assert_eq!(fx("return blurSrc(uv, P.r);").src.as_deref(), Some("r"));
        assert_eq!(
            fx("return blurSrc(vec2f(uv.x, min(uv.y, 1.0)), P.r) + blurSrc(uv, P.r);").src.as_deref(),
            Some("r")
        );
        assert_eq!(fx("return blurSrc(uv, P.r) + blurSrc(uv, P.s);").src, None, "two radii");
        assert_eq!(fx("return blurSrc(uv, P.r * 2.0);").src, None, "worked out");
        assert_eq!(fx("return blurSrc(uv, P.on);").src, None, "not a number");
        assert_eq!(fx("return blurSrc(uv, P.missing);").src, None);
        assert_eq!(
            fx("return myblurSrc(uv, 3.0); // blurSrc(uv, P.r)").src,
            None,
            "other names and comments"
        );
        assert_eq!(fx("return src(uv);"), BlurUses::default());
        // The module says which the prelude reads ahead.
        assert!(module(effect("blur").unwrap()).0.contains("const FAST_BLUR_SRC: bool = true;"));
        assert!(module(effect("blur").unwrap()).0.contains("const FAST_BLUR_BG: bool = false;"));
        for (name, code) in EFFECTS {
            assert_eq!(check(code), Ok(()), "{name}");
        }
        assert_eq!(
            check(&format!(
                "{head}fn effect(uv: vec2f) -> vec4f {{ return blurSrc(uv, P.r * 2.0) + blurBg(uv, 3.0); }}"
            )),
            Ok(())
        );
    }

    #[test]
    fn blur_plans_box_down_further_for_bigger_radii() {
        let plan = |r: f32| BlurPlan::new((1000, 700), r);
        let ds: Vec<u32> = [0.0, 1.5, 6.0, 20.0, 40.0, 80.0].map(|r| plan(r).d).to_vec();
        assert_eq!(ds, [1, 1, 2, 4, 8, 16]);
        for r in [1.5f32, 6.0, 20.0, 40.0, 80.0, 400.0] {
            let p = plan(r);
            // What the passes add up to is the disk's deviation.
            let d = p.d as f32;
            let total = (p.sigma * d).powi(2) + BlurPlan::spread(p.d);
            assert!((total.sqrt() - r * disk_sigma()).abs() < 0.05 * r, "r {r}: {p:?}");
            assert!(p.pairs.len() <= MAX_PAIRS, "{p:?}");
            let sum = p.center + 2.0 * p.pairs.iter().map(|q| q[1]).sum::<f32>();
            assert!((sum - 1.0).abs() < 1e-5, "weights sum to 1: {sum}");
            assert!(p.size.0 <= MAX_BLUR_SIDE && p.size.1 <= MAX_BLUR_SIDE);
            // The margin holds the whole kernel, so the padding blurs in clear.
            assert!(p.pairs.last().map_or(0.0, |q| q[0]) + 1.0 <= p.margin as f32, "{p:?}");
        }
        // The blurred picture's uv puts the node's corners inside the margin.
        let p = plan(20.0);
        let m = p.map((1000, 700));
        let at = |t: f32, i: usize| (t - m[i]) * m[i + 2];
        let texel = 1.0 / p.size.0 as f32;
        assert!((at(0.0, 0) - p.margin as f32 * texel).abs() < 1e-5);
        assert!(at(1.0, 0) <= 1.0 - p.margin as f32 * texel + 1e-5);
        // A big node at a big radius boxes down further to fit a texture.
        assert!(BlurPlan::new((4096, 4096), 6.0).size.0 <= MAX_BLUR_SIDE);
    }

    /// A shader node with `params` over a picture with detail in it (a checker of
    /// 6 px squares over a gradient, a clear corner), and `backdrop` behind, at
    /// `w`x`h` with 8 px of padding, on black.
    fn draw_detail(code: &str, params: Value, (w, h): (u32, u32)) -> Option<crate::headless::Image> {
        let code: &'static str = Box::leak(code.to_owned().into_boxed_str());
        let (pw, ph) = (90u32, 70u32);
        let mut rgba = Vec::new();
        for y in 0..ph {
            for x in 0..pw {
                let on = ((x / 6) + (y / 6)) % 2 == 0;
                let a = if x < 12 && y < 12 { 0 } else { 255 };
                rgba.extend([if on { 250 } else { 20 }, (x * 255 / pw) as u8, (y * 255 / ph) as u8, a]);
            }
        }
        let pixels = Arc::new(Image { width: pw, height: ph, rgba });
        let mut back = Vec::new();
        for y in 0..50u32 {
            for x in 0..50u32 {
                back.extend([if (x / 5 + y / 3) % 2 == 0 { 255 } else { 0 }, 128, 40, 255]);
            }
        }
        let mut spec = spec(code, 8.0, Some(pixels));
        spec.params = params;
        spec.backdrop = Some("ef".repeat(32));
        spec.backdrop_px = Some(Arc::new(Image { width: 50, height: 50, rgba: back }));
        let rect = crate::scene::Rect { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
        let mut layer = crate::scene::Layer::default();
        layer.images.push(crate::scene::ImageItem {
            node: 1,
            blob: "shader:1".into(),
            pixels: None,
            shared: None,
            rect,
            clip: rect,
            radius: 0.0,
            uv: crate::scene::Rect::UNIT,
            turn: 0,
            shader: Some(Arc::new(spec)),
            group: None,
        });
        let list = crate::scene::DrawList { layers: vec![layer], ..Default::default() };
        match crate::headless::render(&list, w, h, 1.0) {
            Ok(img) => Some(img),
            Err(e) if e.starts_with("no GPU adapter") => {
                eprintln!("skipping: {e}");
                None
            }
            Err(e) => panic!("{e}"),
        }
    }

    /// The mean and the 99th percentile of how far apart two drawings' channels are.
    fn difference(a: &crate::headless::Image, b: &crate::headless::Image) -> (f32, u8) {
        let mut d: Vec<u8> = a.pixels.iter().zip(&b.pixels).map(|(x, y)| x.abs_diff(*y)).collect();
        let mean = d.iter().map(|&x| f32::from(x)).sum::<f32>() / d.len() as f32;
        d.sort_unstable();
        (mean, d[d.len() * 99 / 100])
    }

    /// Every built-in blurring effect looks as it did with the prelude's 64-tap
    /// disk, which the same code takes when its radius isn't one param.
    #[test]
    fn blurs_made_ahead_look_like_the_disk() {
        for (name, key) in
            [("blur", "radius"), ("bloom", "radius"), ("frosted", "blur"), ("liquid_glass", "blur")]
        {
            let fast = effect(name).unwrap();
            // `P.key + 0.0` is the same radius, but not one param: the disk.
            let slow = fast.replace(&format!("P.{key})"), &format!("P.{key} + 0.0)"));
            assert_ne!(BlurUses::of(fast), BlurUses::of(&slow), "{name}");
            for r in [1.5, 6.0, 14.0, 30.0] {
                let params = json!({ key: r });
                let (Some(a), Some(b)) =
                    (draw_detail(fast, params.clone(), (240, 180)), draw_detail(&slow, params, (240, 180)))
                else {
                    return;
                };
                let (mean, p99) = difference(&a, &b);
                eprintln!("{name} at {r}: mean {mean:.2}, p99 {p99}");
                assert!(mean < 2.0 && p99 < 16, "{name} at radius {r}: mean {mean:.2}, p99 {p99}");
            }
        }
    }

    /// BLUR_SHOT=file.png: each blurring effect at radius 14, made ahead (left)
    /// and by the disk (right), a row each, to look at.
    #[test]
    #[ignore = "writes a picture"]
    fn blur_shot() {
        let Ok(out) = std::env::var("BLUR_SHOT") else { return };
        let (w, h) = (240u32, 180u32);
        let effects =
            [("blur", "radius"), ("bloom", "radius"), ("frosted", "blur"), ("liquid_glass", "blur")];
        let mut shot = crate::headless::Image {
            width: w * 2 + 8,
            height: (h + 8) * effects.len() as u32,
            pixels: vec![255; ((w * 2 + 8) * (h + 8) * effects.len() as u32 * 4) as usize],
        };
        for (row, (name, key)) in effects.iter().enumerate() {
            let fast = effect(name).unwrap();
            let slow = fast.replace(&format!("P.{key})"), &format!("P.{key} + 0.0)"));
            for (col, code) in [fast, slow.as_str()].iter().enumerate() {
                let img = draw_detail(code, json!({ *key: 14.0 }), (w, h)).unwrap();
                for y in 0..h {
                    let to = (((row as u32 * (h + 8) + y) * shot.width + col as u32 * (w + 8)) * 4) as usize;
                    let from = (y * w * 4) as usize;
                    shot.pixels[to..to + (w * 4) as usize]
                        .copy_from_slice(&img.pixels[from..from + (w * 4) as usize]);
                }
            }
        }
        shot.save_png(std::path::Path::new(&out)).unwrap();
    }

    #[test]
    fn padding_puts_the_picture_inside_it() {
        let spec = spec("", 10.0, None);
        let (layer, lab) = uniforms(&spec, (200, 100), 2.0);
        assert_eq!(layer.rect, [0.0, 0.0, 200.0, 100.0]);
        assert_eq!(layer.content, [0.1, 0.2, 0.9, 0.8]);
        assert_eq!(layer.params, [1.0, 0.25, 2.0, 3.0]);
        // The content rect's corners map to the picture's.
        let to = |u: f32, i: usize| layer.uv[i] + u * layer.uv[i + 2];
        assert!(to(0.1, 0).abs() < 1e-6 && (to(0.9, 0) - 1.0).abs() < 1e-6);
        assert!(to(0.2, 1).abs() < 1e-6 && (to(0.8, 1) - 1.0).abs() < 1e-6);
        assert_eq!(lab.mouse, [0.5; 4]);
    }
}
