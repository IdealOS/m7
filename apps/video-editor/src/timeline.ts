// The timeline: the video's pieces from end to end, and the playhead over them. What's
// kept is filled in; what's taken out is an empty box in its place. Under them a mark
// for each place it can be cut, if that isn't everywhere and there's room for them. Pressing it moves the
// playhead, and dragging takes it along. Covers have a bar each at the
// bottom, and captions under those, to press.

import { group, label, layers, rect, type UiNode } from "moxonkit";
import { type Film, indexAt, last, nearest, type Pieces } from "./pieces.ts";

/** Its height, and of that the pieces' and the marks'. */
export const HEIGHT = 70;
const PIECES = 46;
const MARKS = 5;
/** Where covers' and captions' bars are, in place of the marks: they only come without
 * those. A row each, `LANE` apart. */
const BARS = PIECES + 7;
const LANE = 8;
const BAR = 6;
/** The room between pieces, and the least between marks. */
const GAP = 2;
const LEAST = 6;

/** A bar's frames, and its row. */
export interface Bar {
  readonly id: string;
  readonly from: number;
  readonly to: number;
  readonly lane: 0 | 1;
}

export interface TimelineProps {
  film: Film;
  pieces: () => Pieces;
  frame: () => number;
  bars: () => readonly Bar[];
  selected: () => string | null;
  /** A bar's pressed, or anywhere else. */
  onBar: (id: string | null) => void;
  width: () => number;
  /** `passing` while it's dragged: more are to come. */
  onSeek: (to: number, passing: boolean) => void;
}

export function timeline({ film, pieces, frame, bars, selected, onBar, width, onSeek }: TimelineProps): UiNode {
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
    // How fast, on those that are faster and have the room to say.
    layers(
      () => pieces().map((p, i) => ({ ...p, i })).filter((p) => p.kept && p.speed !== undefined && x(p.to) - x(p.from) > 34),
      (p) => String(p.i),
      (p) => label({ x: () => x(p().from), y: 4 + (PIECES - 18) / 2, w: () => x(p().to) - x(p().from), h: 18, text: () => `${p().speed ?? 1}×`, size: 13, weight: "bold", align: "center", class: "speed" }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      marks,
      String,
      (at) => rect({ x: () => Math.min(width() - 1, x(at())), y: PIECES + 8, w: 1, h: MARKS, color: "$muted" }),
      { x: 0, y: 0, w: width, h: HEIGHT },
    ),
    layers(
      () => [...bars()],
      (c) => c.id,
      (c) => rect({ x: () => x(c().from), y: () => BARS + LANE * c().lane, w: () => Math.max(3, x(c().to) - x(c().from)), h: BAR, radius: 2, class: () => (c().id === selected() ? "span-picked" : "span") }),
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
          const lane = Math.floor((e.y - BARS + 1) / LANE);
          const bar = bars().findLast((b) => b.lane === lane && b.from <= at && at < b.to);
          onBar(bar?.id ?? null);
        }
        const to = Math.min(last(film), nearest(film, (e.x / Math.max(1, e.w)) * film.frames));
        if (to !== frame() || (e.phase === "end" && film.exact)) onSeek(to, e.phase !== "end");
      },
    }),
  );
}
