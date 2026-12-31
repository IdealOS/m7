// Marks as nodes on a canvas: Draw's shapes, and the blur.

import { group, image, layers, path, untrack, type UiNode } from "moxonkit";
import type { Picture } from "../../../sdk/src/picture.ts";
import { type Raw, shapeNode } from "../../../sdk/src/shapenode.ts";
import type { Mark } from "./edit.ts";
import type { Small } from "./store.ts";

/** What a blur shows while there's nothing to blur with. */
const COVERED = "#808080";

/** A mark on the picture. With `raw` it's an object the user can edit. */
export function markNode(m: () => Mark, picture: () => Picture | null, small: () => Small | null, raw?: Raw): UiNode {
  const { id, blur } = untrack(m);
  if (!blur) return shapeNode(m, raw);
  const now = () => raw?.(id);
  const ready = () => small() !== null && small()?.of === picture()?.blob;
  return group(
    {
      ...(raw ? { object: id } : {}),
      x: () => now()?.x ?? m().x,
      y: () => now()?.y ?? m().y,
      w: () => m().w,
      h: () => m().h,
      scale_x: () => now()?.scale_x ?? 1,
      scale_y: () => now()?.scale_y ?? 1,
      clip: true,
    },
    // Until the small copy is made, and under it, nothing of the picture shows.
    // (A path, as a rect is drawn under the pictures of its layer, wherever it comes.)
    path({ x: 0, y: 0, w: () => m().w, h: () => m().h, d: () => `M0 0H${m().w}V${m().h}H0Z`, fill: COVERED }),
    layers(
      () => (ready() ? [small()!.blob] : []),
      (blob) => blob,
      (blob) => image({ x: () => -m().x, y: () => -m().y, w: () => picture()?.w ?? 1, h: () => picture()?.h ?? 1, blob: untrack(blob) }),
      { x: 0, y: 0, w: () => m().w, h: () => m().h },
    ),
  );
}
