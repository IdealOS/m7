// The compositor's built-in effects (Shader Lab's library, in crates/compositor/src/effects),
// imported as text (tools/build-app.ts) for their names and parameters only:
// the compositor runs them, by name.

import bloom from "../../../crates/compositor/src/effects/bloom.wgsl";
import blur from "../../../crates/compositor/src/effects/blur.wgsl";
import border from "../../../crates/compositor/src/effects/border.wgsl";
import chromatic from "../../../crates/compositor/src/effects/chromatic.wgsl";
import color_adjust from "../../../crates/compositor/src/effects/color_adjust.wgsl";
import crt from "../../../crates/compositor/src/effects/crt.wgsl";
import dissolve from "../../../crates/compositor/src/effects/dissolve.wgsl";
import duotone from "../../../crates/compositor/src/effects/duotone.wgsl";
import edge_neon from "../../../crates/compositor/src/effects/edge_neon.wgsl";
import frosted from "../../../crates/compositor/src/effects/frosted.wgsl";
import glitch from "../../../crates/compositor/src/effects/glitch.wgsl";
import grain from "../../../crates/compositor/src/effects/grain.wgsl";
import grayscale_sepia from "../../../crates/compositor/src/effects/grayscale_sepia.wgsl";
import invert from "../../../crates/compositor/src/effects/invert.wgsl";
import lens from "../../../crates/compositor/src/effects/lens.wgsl";
import liquid_glass from "../../../crates/compositor/src/effects/liquid_glass.wgsl";
import opacity from "../../../crates/compositor/src/effects/opacity.wgsl";
import pixelate from "../../../crates/compositor/src/effects/pixelate.wgsl";
import ripple from "../../../crates/compositor/src/effects/ripple.wgsl";
import rounded from "../../../crates/compositor/src/effects/rounded.wgsl";
import shadow from "../../../crates/compositor/src/effects/shadow.wgsl";
import sheen from "../../../crates/compositor/src/effects/sheen.wgsl";
import vignette from "../../../crates/compositor/src/effects/vignette.wgsl";
import wave from "../../../crates/compositor/src/effects/wave.wgsl";
import wobbly from "../../../crates/compositor/src/effects/wobbly.wgsl";
import zoom from "../../../crates/compositor/src/effects/zoom.wgsl";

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
