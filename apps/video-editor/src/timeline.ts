// The timeline: the video's pieces from end to end, and the playhead over them. What's
// kept is filled in; what's taken out is an empty box in its place. Under them a mark
// for each place it can be cut, if that isn't everywhere and there's room for them. Pressing it moves the
// playhead, and dragging takes it along. Covers have a bar each at the bottom, to press.

import { group, layers, rect, type UiNode } from "moxonkit";
import type { Covers } from "./covers.ts";
import { type Film, indexAt, last, nearest, type Pieces } from "./pieces.ts";

/** Its height, and of that the pieces' and the marks'. */
export const HEIGHT = 64;
const PIECES = 46;
const MARKS = 5;
/** Where covers' bars are, in place of the marks: covers only come without those. */
const BARS = PIECES + 7;
const BAR = 8;
/** The room between pieces, and the least between marks. */
const GAP = 2;
const LEAST = 6;

export interface TimelineProps {
  film: Film;
  pieces: () => Pieces;
  frame: () => number;
  covers: () => Covers;
  selected: () => string | null;
  onCover: (id: string) => void;
  width: () => number;
  /** `passing` while it's dragged: more are to come. */
  onSeek: (to: number, passing: boolean) => void;
}

export function timeline({ film, pieces, frame, covers, selected, onCover, width, onSeek }: TimelineProps): UiNode {
  const x = (at: number) => (at / film.frames) * width();
  const here = () => indexAt(pieces(), frame());
  const marks = () => (!film.exact && width() / film.points.length >= LEAST ? [...film.points] : []);
  return group(
    { w: width, h: HEIGHT },
    layers(
      () => pieces().map((p, i) => ({ ...p, i })),
      (p) => String(p.i),
      (p) =>
        rect({
          x: () => x(p().from) + (p().from > 0 ? GAP / 2 : 0),
          y: 4,
          w: () => Math.max(1, x(p().to) - x(p().from) - (p().from > 0 ? GAP / 2 : 0) - (p().to < film.frames ? GAP / 2 : 0)),
          h: PIECES,
          radius: 5,
          class: () => `piece${p().kept ? " kept" : ""}${p().i === here() ? " here" : ""}`,
        }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      marks,
      String,
      (at) => rect({ x: () => Math.min(width() - 1, x(at())), y: PIECES + 8, w: 1, h: MARKS, color: "$muted" }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      () => [...covers()],
      (c) => c.id,
      (c) => rect({ x: () => x(c().from), y: BARS, w: () => Math.max(3, x(c().to) - x(c().from)), h: BAR, radius: 2, class: () => (c().id === selected() ? "span-picked" : "span") }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    rect({ x: () => Math.min(width() - 2, Math.max(0, x(frame()) - 1)), y: 0, w: 2, h: PIECES + 8, class: "playhead" }),
    // Over it all, to hear the pointer.
    rect({
      x: 0,
      y: 0,
      w: width,
      h: HEIGHT,
      color: "transparent",
      onTrack: (e) => {
        if (e.phase === "cancel") return;
        if (e.phase === "start") {
          const at = (e.x / Math.max(1, e.w)) * film.frames;
          const c = e.y >= BARS - 2 ? covers().findLast((k) => k.from <= at && at < k.to) : undefined;
          if (c) onCover(c.id);
        }
        const to = Math.min(last(film), nearest(film, (e.x / Math.max(1, e.w)) * film.frames));
        if (to !== frame() || (e.phase === "end" && film.exact)) onSeek(to, e.phase !== "end");
      },
    }),
  );
}
