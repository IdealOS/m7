// The game in progress as a MahjongGame document: its layout and seed, and the
// steps made and undone. Everything else (the tiles, the undo history) is
// rebuilt by replaying the steps, so the document stays small. The fields are
// checked when read, so a damaged document starts a new game.

import type { Layout } from "./layouts.ts";
import { resume, type Session, type Step } from "./session.ts";

export const MAHJONG_GAME = "MahjongGame";

export interface SavedGame {
  readonly layout: string;
  readonly seed: number;
  readonly steps: readonly Step[];
  readonly undone: readonly Step[];
  readonly played: boolean;
  readonly won: boolean;
}

export function saved(s: Session): SavedGame {
  return { layout: s.layout.id, seed: s.seed, steps: s.steps, undone: s.undone, played: s.played, won: s.won };
}

function isStep(x: unknown): x is Step {
  return x === "shuffle" || x === "restart" || (Array.isArray(x) && x.length === 2 && x.every((n) => Number.isInteger(n) && n >= 0));
}

function steps(x: unknown): Step[] | null {
  return Array.isArray(x) && x.every(isStep) ? x : null;
}

/** The session a MahjongGame document's `data` saved, or null if it isn't one
 * on one of `layouts`. */
export function restore(data: Record<string, unknown>, layouts: readonly Layout[]): Session | null {
  const layout = layouts.find((l) => l.id === data.layout);
  const { seed } = data;
  const done = steps(data.steps);
  const undone = steps(data.undone ?? []);
  if (!layout || typeof seed !== "number" || !Number.isInteger(seed) || !done || !undone) return null;
  const s = resume(layout, seed, done, undone);
  // A game counted before stays counted, even if the moves were all undone.
  return { ...s, played: s.played || data.played === true, won: s.won || data.won === true };
}
