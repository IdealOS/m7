// Captions as nodes: over the picture, scaled to it, and on a canvas in the video's own
// pixels, to export.

import { type AppWindow, canvas, group, label, layers, rect, type UiNode, untrack } from "moxonkit";
import type { Overlay } from "../../../sdk/src/protocol.ts";
import { ROW } from "../../../sdk/src/shapes.ts";
import { type Caption, type Captions, look, type Look, said } from "./captions.ts";

type Size = { readonly w: number; readonly h: number };

/** One's band and words, `k` times the size `l` says, at `x`, `y`. */
function drawn(l: () => Look, k: () => number, x: () => number, y: () => number): UiNode {
  return group(
    { x, y, w: () => l().w * k(), h: () => l().h * k() },
    rect({ x: 0, y: 0, w: () => l().w * k(), h: () => l().h * k(), radius: () => l().radius * k(), color: "#000000c0" }),
    layers(
      () => l().lines.map((text, i) => ({ text, i })),
      (line) => String(line.i),
      (line) =>
        label({
          x: 0,
          y: () => (l().h / 2 + (line().i - l().lines.length / 2) * l().letters * ROW) * k(),
          w: () => l().w * k(),
          h: () => l().letters * ROW * k(),
          text: () => line().text,
          size: () => l().letters * k(),
          weight: "bold",
          align: "center",
          color: "#ffffff",
        }),
      { x: 0, y: 0, w: () => l().w * k(), h: () => l().h * k() },
    ),
  );
}

/** `captions` over a picture shown `size` big of a video that's `film` big. */
export function captionlay(captions: () => Captions, film: () => Size, size: () => Size): UiNode {
  const k = () => size().w / film().w;
  return layers(
    () => [...said(captions())],
    (c) => c.id,
    (c) => {
      const l = () => look(c(), film());
      return drawn(l, k, () => l().x * k(), () => l().y * k());
    },
    { x: 0, y: 0, w: () => size().w, h: () => size().h },
  );
}

/** The caption shown at `x`, `y` of a picture `size` big, if there is one. */
export function captionAt(captions: Captions, film: Size, size: Size, x: number, y: number): Caption | undefined {
  const k = size.w / film.w;
  return said(captions).findLast((c) => {
    const l = look(c, film);
    return x >= l.x * k && x < (l.x + l.w) * k && y >= l.y * k && y < (l.y + l.h) * k;
  });
}

/** A canvas for each of `captions`, a pixel to one of the video's: only there while
 * they're exported. */
export function sheets(captions: () => Captions, film: () => Size, made: Map<string, UiNode>): UiNode {
  return layers(
    () => [...captions()],
    (c) => c.id,
    (c) => {
      const { id } = untrack(c);
      const l = untrack(() => look(c(), film()));
      const sheet = canvas({ x: 0, y: 0, w: 10, h: 10, page: [l.w, l.h] }, drawn(() => l, () => 1, () => 0, () => 0));
      made.set(id, sheet);
      return sheet;
    },
    { x: 0, y: 0, w: 0, h: 0, clip: true },
  );
}

/** Each of `captions` as a picture for videod to lay over the video. */
export async function exported(window: AppWindow, captions: Captions, film: Size, made: ReadonlyMap<string, UiNode>): Promise<Overlay[]> {
  const out: Overlay[] = [];
  for (const c of captions) {
    const { blob } = await window.exportCanvas(made.get(c.id)!, { format: "png" });
    const l = look(c, film);
    out.push({ from: c.from, to: c.to, x: l.x / film.w, y: l.y / film.h, blob });
  }
  return out;
}
