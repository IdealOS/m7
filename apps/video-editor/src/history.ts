// The edits made, to undo. Each step is the whole edit as it was.

import type { Captions } from "./captions.ts";
import type { Covers } from "./covers.ts";
import type { Pieces } from "./pieces.ts";
import type { Titles } from "./titles.ts";

export interface Edit {
  readonly pieces: Pieces;
  readonly covers: Covers;
  readonly captions: Captions;
  readonly titles: Titles;
}

export interface History {
  readonly past: readonly Edit[];
  readonly now: Edit;
  readonly future: readonly Edit[];
  /** What the last step was, if more like it join it: typing in a caption or a title. */
  readonly run?: string;
}

/** The most steps kept. */
const STEPS = 200;

export const start = (now: Edit): History => ({ past: [], now, future: [] });

export const edited = (h: History, change: Partial<Edit>, run?: string): History => {
  const now = { ...h.now, ...change };
  if (now.pieces === h.now.pieces && now.covers === h.now.covers && now.captions === h.now.captions && now.titles === h.now.titles) return h;
  const past = run !== undefined && run === h.run ? h.past : [...h.past, h.now].slice(-STEPS);
  return { past, now, future: [], ...(run === undefined ? {} : { run }) };
};

export function undo(h: History): History {
  const last = h.past.at(-1);
  return last ? { past: h.past.slice(0, -1), now: last, future: [h.now, ...h.future] } : h;
}

export function redo(h: History): History {
  const [next, ...future] = h.future;
  return next ? { past: [...h.past, h.now], now: next, future } : h;
}
