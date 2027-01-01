// Boxes that hide part of the picture for part of the video. A box's place and size are
// parts of the picture's (0 to 1), and its frames are the original's, as pieces' are: so
// it stays on what it hides whatever's cut. videod works them into the pictures as it
// saves; until then they're only shown on top.

import { cropped, type Hold, holdAt } from "../../markup/src/edit.ts";
import type { Film } from "./pieces.ts";

export interface Cover {
  readonly id: string;
  /** Its first frame, and the one after its last. */
  readonly from: number;
  readonly to: number;
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  /** Filled in, which leaves nothing of what was there, or blurred. */
  readonly kind: "fill" | "blur";
}

export type Covers = readonly Cover[];
type Size = { readonly w: number; readonly h: number };

/** How long a new one is, in seconds, and the most there can be (videod's). */
const LASTS = 5;
export const MOST = 200;

/** The ones over frame `at`. */
export const over = <T extends Span>(all: readonly T[], at: number): readonly T[] => all.filter((c) => c.from <= at && at < c.to);

/** A new one in the middle of the picture, from frame `at`: filled in, to be sure. */
export function placed(film: Film, at: number, id: string): Cover {
  const from = Math.max(0, Math.min(film.frames - 1, at));
  return { id, from, to: Math.min(film.frames, from + Math.round(LASTS * film.frameRate)), x: 0.35, y: 0.4, w: 0.3, h: 0.2, kind: "fill" };
}

export const changed = <T extends { readonly id: string }>(all: readonly T[], id: string, change: Partial<T>): readonly T[] => all.map((c) => (c.id === id ? { ...c, ...change } : c));

/** Frames `from` up to `to`: a cover's, or a caption's. */
type Span = { readonly from: number; readonly to: number };

/** `c` starting at frame `at`; if that's past its end, for as long as it was. */
export const startingAt = (c: Span, at: number, film: Film): Span => ({ from: at, to: at < c.to ? c.to : Math.min(film.frames, at + c.to - c.from) });

/** `c` with `at` its last frame; if that's before its start, for as long as it was. */
export const endingAt = (c: Span, at: number): Span => ({ from: at >= c.from ? c.from : Math.max(0, at + 1 - (c.to - c.from)), to: at + 1 });

/** Its box in a picture `size` big. */
export const boxIn = (c: Cover, { w, h }: Size) => ({ x: c.x * w, y: c.y * h, w: c.w * w, h: c.h * h });

const picture = ({ w, h }: Size) => ({ blob: "", w, h, turn: 0 as const });

/** What a press at `x`, `y` takes hold of: the topmost cover there, and what of it. */
export function heldAt(covers: Covers, x: number, y: number, size: Size, near: number): { cover: Cover; hold: Hold } | null {
  for (const cover of covers.toReversed()) {
    const hold = holdAt(boxIn(cover, size), x, y, near, picture(size));
    if (hold.kind !== "new") return { cover, hold };
  }
  return null;
}

/** `c` as `hold` has been dragged from one place to another. */
export function dragged(c: Cover, hold: Hold, from: readonly [number, number], to: readonly [number, number], size: Size): Cover {
  const b = cropped(boxIn(c, size), hold, from, to, picture(size));
  return { ...c, x: b.x / size.w, y: b.y / size.h, w: b.w / size.w, h: b.h / size.h };
}

/** Covers as a document keeps them, and read from one: what isn't one is left out. */
export function readCovers(data: unknown, film: Film): Covers {
  if (!Array.isArray(data)) return [];
  const part = (n: unknown): n is number => typeof n === "number" && n >= 0 && n <= 1;
  const frame = (n: unknown): n is number => Number.isInteger(n) && (n as number) >= 0 && (n as number) <= film.frames;
  return (data as (Partial<Cover> | null)[])
    .filter((c): c is Cover => {
      if (!c || typeof c.id !== "string" || !frame(c.from) || !frame(c.to) || c.from >= c.to) return false;
      return part(c.x) && part(c.y) && part(c.w) && part(c.h) && c.w > 0 && c.h > 0 && (c.kind === "fill" || c.kind === "blur");
    })
    .slice(0, MOST)
    .map(({ id, from, to, x, y, w, h, kind }) => ({ id, from, to, x, y, w, h, kind }));
}
