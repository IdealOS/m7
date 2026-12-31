// The compositor's built-in effects (Shader Lab's library, in crates/ui/src/effects),
// imported as text (tools/build-app.ts) for their names and parameters only:
// the compositor runs them, by name.

import bloom from "../../../crates/ui/src/effects/bloom.wgsl";
import blur from "../../../crates/ui/src/effects/blur.wgsl";
import border from "../../../crates/ui/src/effects/border.wgsl";
import chromatic from "../../../crates/ui/src/effects/chromatic.wgsl";
import color_adjust from "../../../crates/ui/src/effects/color_adjust.wgsl";
import crt from "../../../crates/ui/src/effects/crt.wgsl";
import dissolve from "../../../crates/ui/src/effects/dissolve.wgsl";
import duotone from "../../../crates/ui/src/effects/duotone.wgsl";
import edge_neon from "../../../crates/ui/src/effects/edge_neon.wgsl";
import frosted from "../../../crates/ui/src/effects/frosted.wgsl";
import glitch from "../../../crates/ui/src/effects/glitch.wgsl";
import grain from "../../../crates/ui/src/effects/grain.wgsl";
import grayscale_sepia from "../../../crates/ui/src/effects/grayscale_sepia.wgsl";
import invert from "../../../crates/ui/src/effects/invert.wgsl";
import lens from "../../../crates/ui/src/effects/lens.wgsl";
import liquid_glass from "../../../crates/ui/src/effects/liquid_glass.wgsl";
import opacity from "../../../crates/ui/src/effects/opacity.wgsl";
import pixelate from "../../../crates/ui/src/effects/pixelate.wgsl";
import ripple from "../../../crates/ui/src/effects/ripple.wgsl";
import rounded from "../../../crates/ui/src/effects/rounded.wgsl";
import shadow from "../../../crates/ui/src/effects/shadow.wgsl";
import sheen from "../../../crates/ui/src/effects/sheen.wgsl";
import vignette from "../../../crates/ui/src/effects/vignette.wgsl";
import wave from "../../../crates/ui/src/effects/wave.wgsl";
import wobbly from "../../../crates/ui/src/effects/wobbly.wgsl";
import zoom from "../../../crates/ui/src/effects/zoom.wgsl";

/** Each effect's source, by file name. */
export const SOURCES: Record<string, string> = {
  bloom,
  blur,
  border,
  chromatic,
  color_adjust,
  crt,
  dissolve,
  duotone,
  edge_neon,
  frosted,
  glitch,
  grain,
  grayscale_sepia,
  invert,
  lens,
  liquid_glass,
  opacity,
  pixelate,
  ripple,
  rounded,
  shadow,
  sheen,
  vignette,
  wave,
  wobbly,
  zoom,
};
