//! The built-in effects a `shader` node ([`protocol::NodeKind::Shader`]) can name,
//! and what such a node draws in a frame ([`ShaderSpec`]): what the draw list
//! holds. Running one on the GPU is [`crate::shader`]'s.

use std::sync::Arc;

use protocol::NodeId;
use serde_json::Value;

use crate::image::Image;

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
    pub(crate) fn backdrop_pixels(&self) -> Option<&Arc<Image>> {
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
