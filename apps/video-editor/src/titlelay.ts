// Title cards as nodes: in place of the picture, scaled to it, and on a canvas in the
// video's own pixels, to export.

import { type AppWindow, canvas, each, group, label, layers, rect, type UiNode, untrack } from "moxonkit";
import type { Card } from "../../../sdk/src/protocol.ts";
import { ROW } from "../../../sdk/src/shapes.ts";
import { fades, lines, type Title, type Titles } from "./titles.ts";

type Size = { readonly w: number; readonly h: number };

/** `t`'s card for a video that's `film` big, shown `size` big. */
function drawn(t: () => Title, film: () => Size, size: () => Size): UiNode {
  const k = () => size().w / film().w;
  const all = { x: 0, y: 0, w: () => size().w, h: () => size().h };
  return group(
    all,
    rect({ ...all, color: "#000000" }),
    layers(
      () => lines(t(), film()).map((l, i) => ({ ...l, i })),
      (l) => String(l.i),
      (l) =>
        label({
          x: 0,
          y: () => l().y * k(),
          w: () => size().w,
          h: () => l().size * ROW * k(),
          text: () => l().text,
          size: () => l().size * k(),
          weight: () => (l().small ? "normal" : "bold"),
          align: "center",
          color: () => (l().small ? "#c8c8c8" : "#ffffff"),
        }),
      all,
    ),
  );
}

/** The card there is to see, over where the picture is. */
export function titlelay(title: () => Title | undefined, film: () => Size, size: () => Size): UiNode {
  return each(
    () => (title() ? [title()!] : []),
    (t) => t.id,
    (t) => group({ w: () => size().w, h: () => size().h }, drawn(t, film, size)),
    { x: 0, y: 0, hidden: () => title() === undefined },
  );
}

/** A canvas for each of `titles`, a pixel to one of the video's: only there while they're
 * exported. */
export function cards(titles: () => Titles, film: () => Size, made: Map<string, UiNode>): UiNode {
  return layers(
    () => [...titles()],
    (t) => t.id,
    (t) => {
      const size = untrack(film);
      const card = canvas({ x: 0, y: 0, w: 10, h: 10, page: [size.w, size.h] }, drawn(t, () => size, () => size));
      made.set(untrack(t).id, card);
      return card;
    },
    { x: 0, y: 0, w: 0, h: 0, clip: true },
  );
}

/** Each of `titles` as a picture, for videod to show before the part it says. */
export async function exported(window: AppWindow, titles: readonly { before: number; title: Title }[], made: ReadonlyMap<string, UiNode>): Promise<Card[]> {
  const out: Card[] = [];
  for (const { before, title } of titles) {
    const { blob } = await window.exportCanvas(made.get(title.id)!, { format: "png" });
    out.push({ before, frames: title.frames, blob, ...fades({ kind: "card", title }) });
  }
  return out;
}
