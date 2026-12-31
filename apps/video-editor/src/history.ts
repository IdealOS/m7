// The edits made, to undo. Each step is the whole edit as it was.

import type { Covers } from "./covers.ts";
import type { Pieces } from "./pieces.ts";

export interface Edit {
  readonly pieces: Pieces;
  readonly covers: Covers;
}

export interface History {
  readonly past: readonly Edit[];
  readonly now: Edit;
  readonly future: readonly Edit[];
}

/** The most steps kept. */
const STEPS = 200;

export const start = (now: Edit): History => ({ past: [], now, future: [] });

export const edited = (h: History, change: Partial<Edit>): History => {
  const now = { ...h.now, ...change };
  return now.pieces === h.now.pieces && now.covers === h.now.covers ? h : { past: [...h.past, h.now].slice(-STEPS), now, future: [] };
};

export function undo(h: History): History {
  const last = h.past.at(-1);
  return last ? { past: h.past.slice(0, -1), now: last, future: [h.now, ...h.future] } : h;
}

export function redo(h: History): History {
  const [next, ...future] = h.future;
  return next ? { past: [...h.past, h.now], now: next, future } : h;
}
